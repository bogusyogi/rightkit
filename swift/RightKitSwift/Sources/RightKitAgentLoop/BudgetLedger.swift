import Foundation

/// The agent's spending record: the caps, the day and month totals, and the calls still pending. The file name
/// and every message come from the app.
public actor BudgetLedger {
    struct Pending: Codable, Sendable { var micro: Int; var day: String }

    struct State: Codable, Sendable {
        var version = 1
        var dailyCapCents: Int?
        var monthlyCapCents: Int?
        var spentMicro: [String: Int] = [:]
        var pending: [String: Pending] = [:]
    }

    public struct Snapshot: Sendable, Equatable {
        public var dailyCapCents: Int?
        public var monthlyCapCents: Int?
        public var spentTodayMicro: Int
        public var spentMonthMicro: Int
        public var unreadable: Bool
    }

    public static let microPerCent = 10_000

    private let url: URL
    private let wording: AgentWording
    private var state: State
    private var unreadable = false

    public init(directory: URL, fileName: String, wording: AgentWording) {
        url = directory.appendingPathComponent(fileName)
        self.wording = wording
        var loaded = State()
        var broken = false
        // Only a file that is not there is a fresh record. One that cannot be read, or cannot be decoded, stops
        // all spending and is left as it is.
        do {
            loaded = try JSONDecoder().decode(State.self, from: Data(contentsOf: url))
        } catch CocoaError.fileReadNoSuchFile {
        } catch {
            broken = true
        }
        for (_, pending) in loaded.pending { loaded.spentMicro[pending.day, default: 0] += pending.micro }
        let hadPending = !loaded.pending.isEmpty
        loaded.pending = [:]
        if let cutoff = Calendar.current.date(byAdding: .day, value: -62, to: .now) {
            let oldest = Self.dayKey(cutoff)
            loaded.spentMicro = loaded.spentMicro.filter { $0.key >= oldest }
        }
        state = loaded
        unreadable = broken
        if hadPending && !broken { try? Self.write(loaded, to: url) }
    }

    /// Always the Gregorian day: with the device's own calendar, a change of calendar would hide recorded spending.
    static func dayKey(_ date: Date) -> String {
        let parts = Calendar(identifier: .gregorian).dateComponents([.year, .month, .day], from: date)
        return String(format: "%04d-%02d-%02d", parts.year ?? 0, parts.month ?? 0, parts.day ?? 0)
    }

    public func snapshot(now: Date = .now) -> Snapshot {
        let day = Self.dayKey(now)
        return Snapshot(dailyCapCents: state.dailyCapCents, monthlyCapCents: state.monthlyCapCents,
                        spentTodayMicro: spent(day: day, month: String(day.prefix(7)), daily: true),
                        spentMonthMicro: spent(day: day, month: String(day.prefix(7)), daily: false),
                        unreadable: unreadable)
    }

    public func setCaps(dailyCents: Int, monthlyCents: Int) throws {
        guard dailyCents > 0, monthlyCents > 0, dailyCents <= monthlyCents else {
            throw AgentError.budget(wording.capsInvalid)
        }
        guard !unreadable else { throw unreadableError }
        var next = state
        next.dailyCapCents = dailyCents
        next.monthlyCapCents = monthlyCents
        try Self.write(next, to: url)
        state = next
    }

    /// The owner's explicit reset: the bad record is renamed beside the new one, never written over.
    public func resetUnreadable() throws {
        guard unreadable else { return }
        let aside = url.appendingPathExtension("unreadable-\(UUID().uuidString)")
        do { try FileManager.default.moveItem(at: url, to: aside) } catch CocoaError.fileNoSuchFile {}
        let fresh = State()
        try Self.write(fresh, to: url)
        state = fresh
        unreadable = false
    }

    public func reserve(micro: Int, now: Date = .now) throws -> String {
        guard !unreadable else { throw unreadableError }
        guard let daily = state.dailyCapCents, let monthly = state.monthlyCapCents else {
            throw AgentError.budget(wording.capsMissing)
        }
        let day = Self.dayKey(now)
        let month = String(day.prefix(7))
        let dayAfter = spent(day: day, month: month, daily: true) + micro
        let monthAfter = spent(day: day, month: month, daily: false) + micro
        if dayAfter > daily * Self.microPerCent {
            throw AgentError.budget(wording.overDailyCap.replacingOccurrences(
                of: "{cap}", with: Self.dollars(daily * Self.microPerCent)))
        }
        if monthAfter > monthly * Self.microPerCent {
            throw AgentError.budget(wording.overMonthlyCap.replacingOccurrences(
                of: "{cap}", with: Self.dollars(monthly * Self.microPerCent)))
        }
        let id = UUID().uuidString
        var next = state
        next.pending[id] = Pending(micro: micro, day: day)
        do { try Self.write(next, to: url) } catch {
            throw AgentError.budget(wording.recordNotSaved)
        }
        state = next
        return id
    }

    /// Throws when the record cannot be saved; the call then stays pending and counted.
    public func settle(_ id: String, actualMicro: Int) throws {
        guard let pending = state.pending[id] else { return }
        var next = state
        next.pending[id] = nil
        next.spentMicro[pending.day, default: 0] += max(actualMicro, 0)
        do { try Self.write(next, to: url) } catch {
            state.pending[id]?.micro = max(pending.micro, actualMicro)
            throw error
        }
        state = next
    }

    public func settleUnknown(_ id: String) throws {
        guard let pending = state.pending[id] else { return }
        try settle(id, actualMicro: pending.micro)
    }

    public func release(_ id: String) throws {
        var next = state
        guard next.pending.removeValue(forKey: id) != nil else { return }
        try Self.write(next, to: url)
        state = next
    }

    private func spent(day: String, month: String, daily: Bool) -> Int {
        var total = 0
        for (key, value) in state.spentMicro where daily ? key == day : key.hasPrefix(month) { total += value }
        for (_, pending) in state.pending where daily ? pending.day == day : pending.day.hasPrefix(month) {
            total += pending.micro
        }
        return total
    }

    private var unreadableError: AgentError { .budget(wording.recordUnreadable) }

    public static func dollars(_ micro: Int) -> String {
        String(format: "$%.2f", Double(micro) / 1_000_000)
    }

    private static func write(_ state: State, to url: URL) throws {
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        let data = try JSONEncoder().encode(state)
        try data.write(to: url, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
    }
}
