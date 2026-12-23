import Foundation
import RightKitSystem

/// Keeps a plugin installed in the agent harnesses a helper program knows: looks every few minutes
/// and asks before installing into a harness that needs the owner's approval of the plugin's hooks.
@MainActor
public final class RightKitPluginConsentFlow {
    public struct Row: Equatable, Sendable {
        public let harness: String
        public let state: String
        public let action: String
        public let note: String
    }

    public enum Card: Equatable, Sendable {
        case ask(String)
        case installing(String)
        /// `note` is the helper's own reason, nil when it gave no answer about the harness.
        case finished(String, installed: Bool, note: String?)
    }

    public enum Choice: Sendable {
        case allow
        case decline
        /// Anything else the card offers, such as closing it.
        case other
    }

    public enum Event: Sendable {
        case noAnswer
        case changed(Row)
        case failed(Row)
        case declined(String)
        case answered(harness: String, state: String?)
    }

    public struct Host {
        public var enabled: @MainActor () -> Bool
        /// `<helper> chat plugins <arguments> --json`, given at most `timeout` seconds. Blocking.
        public var plugins: @Sendable (_ arguments: [String], _ timeout: TimeInterval) -> Data?
        public var blocked: @MainActor () -> Bool
        public var present: @MainActor (Card?) -> Bool
        public var record: @MainActor (Event) -> Void

        public init(
            enabled: @escaping @MainActor () -> Bool,
            plugins: @escaping @Sendable ([String], TimeInterval) -> Data?,
            blocked: @escaping @MainActor () -> Bool,
            present: @escaping @MainActor (Card?) -> Bool,
            record: @escaping @MainActor (Event) -> Void
        ) {
            self.enabled = enabled
            self.plugins = plugins
            self.blocked = blocked
            self.present = present
            self.record = record
        }
    }

    public static let interval: TimeInterval = 600
    private static let firstDelay: TimeInterval = 15
    private static let resultSeconds: UInt64 = 8

    private let host: Host
    private let slot: RightKitCardSlot<Card>
    private var timer: Timer?
    private var started = false
    private var running = false
    private var waiting: [String] = []
    private var closed: Set<String> = []

    public init(host: Host) {
        self.host = host
        slot = RightKitCardSlot(retriesWhenBlocked: false, blocked: host.blocked, present: host.present)
    }

    public var holdsScreen: Bool { slot.holdsScreen }
    public func redraw() { slot.redraw() }
    public func slotChanged() { slot.slotChanged() }

    public func start() {
        guard !started else { return }
        started = true
        DispatchQueue.main.asyncAfter(deadline: .now() + Self.firstDelay) { [weak self] in
            MainActor.assumeIsolated { self?.scan() }
        }
        let timer = Timer(timeInterval: Self.interval, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.scan() }
        }
        timer.tolerance = Self.interval / 10
        RunLoop.main.add(timer, forMode: .common)
        self.timer = timer
    }

    public func stop() {
        started = false
        timer?.invalidate()
        timer = nil
        waiting = []
        slot.withdraw()
    }

    public func turnedOn() {
        closed = []
        start()
        let plugins = host.plugins
        Task { [weak self] in
            _ = await Task.detached(priority: .utility) {
                plugins(["--reset-declined", "--status"], 30)
            }.value
            self?.scan()
        }
    }

    private func scan() {
        guard started, host.enabled(), !running else { return }
        running = true
        let plugins = host.plugins
        Task { [weak self] in
            let data = await Task.detached(priority: .utility) { plugins([], 180) }.value
            self?.finished(data)
        }
    }

    private func finished(_ data: Data?) {
        running = false
        guard host.enabled(), let rows = Self.rows(data) else {
            host.record(.noAnswer)
            return
        }
        for row in rows where row.action == "changed" { host.record(.changed(row)) }
        for row in rows where row.state == "failed" { host.record(.failed(row)) }
        waiting = rows.filter { $0.state == "approvalPending" }.map(\.harness).filter { !closed.contains($0) }
        if slot.card == nil, let harness = waiting.first { slot.show(.ask(harness)) }
        if waiting.isEmpty, case .ask? = slot.card { slot.withdraw() }
    }

    nonisolated static func rows(_ data: Data?) -> [Row]? {
        guard let data,
              let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let list = object["harnesses"] as? [[String: Any]] else { return nil }
        return list.compactMap { entry in
            guard let harness = entry["harness"] as? String, let state = entry["state"] as? String else { return nil }
            return Row(harness: harness, state: state, action: entry["action"] as? String ?? "",
                       note: entry["note"] as? String ?? "")
        }
    }

    public func choose(_ choice: Choice) {
        guard let current = slot.card else { return }
        switch current {
        case .ask(let harness):
            switch choice {
            case .allow:
                answer(harness, allow: true)
            case .decline:
                answer(harness, allow: false)
            case .other:
                closed.insert(harness)
                waiting.removeAll { $0 == harness }
                slot.withdraw()
                next()
            }
        case .installing, .finished:
            slot.withdraw()
            next()
        }
    }

    private func answer(_ harness: String, allow: Bool) {
        waiting.removeAll { $0 == harness }
        let plugins = host.plugins
        guard allow else {
            slot.withdraw()
            Task.detached(priority: .utility) { _ = plugins(["--decline", harness], 30) }
            host.record(.declined(harness))
            next()
            return
        }
        slot.show(.installing(harness))
        Task { [weak self] in
            let data = await Task.detached(priority: .utility) { plugins(["--allow", harness], 180) }.value
            self?.installed(harness, data)
        }
    }

    private func installed(_ harness: String, _ data: Data?) {
        let row = Self.rows(data)?.first { $0.harness == harness }
        host.record(.answered(harness: harness, state: row?.state))
        guard slot.card == .installing(harness) else { return }
        slot.show(.finished(harness, installed: row?.state == "installed", note: row?.note))
        slot.expire(after: Self.resultSeconds) { [weak self] in self?.next() }
    }

    private func next() {
        if slot.card == nil, let harness = waiting.first(where: { !closed.contains($0) }) {
            slot.show(.ask(harness))
        }
    }
}
