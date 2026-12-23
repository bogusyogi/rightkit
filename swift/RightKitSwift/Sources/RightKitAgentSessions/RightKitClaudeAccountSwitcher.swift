import Combine
import Foundation

/// Runs one "bring the chats across accounts" pass at a time and shows its result for a moment.
@MainActor
public final class RightKitClaudeChatSync: ObservableObject {
    public enum Outcome: Equatable, Sendable {
        case synced(Int)
        case nothing
        case failed
    }

    @Published public private(set) var isRunning = false
    @Published public private(set) var result: Outcome?
    private var generation = 0
    private let resultSeconds: UInt64
    private let sync: @Sendable () -> Int?

    /// `sync` blocks and answers how many records it copied, or nil when it failed.
    public init(resultSeconds: UInt64 = 4, sync: @escaping @Sendable () -> Int?) {
        self.resultSeconds = resultSeconds
        self.sync = sync
    }

    public func run() {
        guard !isRunning else { return }
        isRunning = true
        result = nil
        generation += 1
        let sync = sync
        Task { @MainActor in
            let copied = await Task.detached(priority: .utility, operation: { sync() }).value
            self.finish(copied)
        }
    }

    private func finish(_ copied: Int?) {
        isRunning = false
        if let copied {
            result = copied > 0 ? .synced(copied) : .nothing
        } else {
            result = .failed
        }
        generation += 1
        let mine = generation
        Task { @MainActor in
            try? await Task.sleep(nanoseconds: self.resultSeconds * 1_000_000_000)
            if self.generation == mine { self.result = nil }
        }
    }
}

/// The Claude Desktop accounts a helper program keeps in slots: lists them, switches, adds one, and
/// offers to bring chats into an account that was just found. The helper does the work; this holds
/// what to show while it does.
@MainActor
public final class RightKitClaudeAccountSwitcher: ObservableObject {
    public struct Slot: Equatable, Identifiable, Sendable {
        public let slot: String
        public let label: String
        public let active: Bool
        public let current: Bool
        public let signedIn: Bool
        public let account: String?
        public var id: String { slot }

        public init(slot: String, label: String, active: Bool, current: Bool, signedIn: Bool, account: String?) {
            self.slot = slot
            self.label = label
            self.active = active
            self.current = current
            self.signedIn = signedIn
            self.account = account
        }

        /// Whether this is the account a ring shows; with no ring account, the current slot.
        public func isTicked(ringAccount: String?) -> Bool {
            guard let ringAccount, !ringAccount.isEmpty else { return current }
            guard let account else { return false }
            return account == ringAccount || account.hasPrefix(ringAccount) || ringAccount.hasPrefix(account)
        }
    }

    public enum Busy: Equatable, Sendable {
        case idle
        case switching(String)
        case adding
    }

    public enum Failure: Equatable, Sendable {
        case bringIn
        case add
        case switching
        /// What the helper itself said went wrong.
        case reported(String)
    }

    public struct NewAccount: Equatable, Sendable {
        public let id: String
        public let label: String
        public let count: Int?
    }

    public struct Host {
        /// Whether the switcher is shown and lists accounts at all.
        public var enabled: @MainActor () -> Bool
        /// Whether newly found accounts are offered.
        public var offersEnabled: @MainActor () -> Bool
        /// `<helper> claude desktop <arguments>`, answering its JSON.
        public var desktop: @Sendable ([String], TimeInterval) -> Data?
        /// The helper's account list as JSON, read when nothing fresh was published.
        public var accounts: @Sendable () -> Data?
        /// Blocks; the number of records copied, or nil when it failed.
        public var sync: @Sendable () -> Int?
        /// The account scan another process publishes.
        public var publishedFile: @MainActor () -> URL
        /// Posted with `userInfo["new"]` when a scan finds accounts.
        public var foundNotification: Notification.Name
        public var answeredKey: String
        public var defaultName: @MainActor (String) -> String

        public init(
            enabled: @escaping @MainActor () -> Bool,
            offersEnabled: @escaping @MainActor () -> Bool,
            desktop: @escaping @Sendable ([String], TimeInterval) -> Data?,
            accounts: @escaping @Sendable () -> Data?,
            sync: @escaping @Sendable () -> Int?,
            publishedFile: @escaping @MainActor () -> URL,
            foundNotification: Notification.Name,
            answeredKey: String,
            defaultName: @escaping @MainActor (String) -> String
        ) {
            self.enabled = enabled
            self.offersEnabled = offersEnabled
            self.desktop = desktop
            self.accounts = accounts
            self.sync = sync
            self.publishedFile = publishedFile
            self.foundNotification = foundNotification
            self.answeredKey = answeredKey
            self.defaultName = defaultName
        }
    }

    private static let staleSeconds: TimeInterval = 10
    private static let waitingPollSeconds: UInt64 = 4
    private static let failureSeconds: UInt64 = 6
    private nonisolated static let publishedMaxAge: TimeInterval = 600

    @Published public private(set) var slots: [Slot] = []
    @Published public private(set) var busy: Busy = .idle
    @Published public private(set) var waitingForSignIn = false
    @Published public private(set) var failure: Failure?
    @Published public private(set) var newAccount: NewAccount?
    @Published public private(set) var bringingIn = false

    private let host: Host
    private var scanObserver: NSObjectProtocol?
    private var lastList: Date?
    private var listing = false
    private var generation = 0
    private var publishedMTime: Date?
    private var publishedIDs: Set<String>?
    private var publishTimer: Timer?

    public init(host: Host) { self.host = host }

    public var isEnabled: Bool { host.enabled() }

    public var showsOffer: Bool { host.offersEnabled() && busy == .idle && newAccount != nil }

    public func watchScan() {
        startPublishWatch()
        guard scanObserver == nil else { return }
        scanObserver = NotificationCenter.default.addObserver(
            forName: host.foundNotification, object: nil, queue: .main
        ) { [weak self] note in
            let ids = note.userInfo?["new"] as? [String] ?? []
            MainActor.assumeIsolated { self?.scanFound(ids) }
        }
    }

    private var answered: Set<String> {
        Set(UserDefaults.standard.stringArray(forKey: host.answeredKey) ?? [])
    }

    /// Chats per account from a scan published in the last ten minutes.
    nonisolated static func publishedCounts(_ data: Data, now: Date = Date()) -> [String: Int]? {
        guard let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let scanned = (object["scanned_ms"] as? NSNumber)?.doubleValue,
              now.timeIntervalSince1970 - scanned / 1000 <= publishedMaxAge,
              let roots = (object["found"] as? [String: Any])?["roots"] as? [[String: Any]] else { return nil }
        var counts: [String: Int] = [:]
        for root in roots {
            for account in root["accounts"] as? [[String: Any]] ?? [] {
                if let id = account["account"] as? String {
                    counts[id, default: 0] += account["chats"] as? Int ?? 0
                }
            }
        }
        return counts
    }

    private func readPublished() -> [String: Int]? {
        guard let data = try? Data(contentsOf: host.publishedFile()) else { return nil }
        return Self.publishedCounts(data)
    }

    private func startPublishWatch() {
        guard publishTimer == nil else { return }
        publishTimer = Timer.scheduledTimer(withTimeInterval: Self.staleSeconds, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.checkPublished() }
        }
        checkPublished()
    }

    public func stopPublishWatch() {
        publishTimer?.invalidate()
        publishTimer = nil
    }

    private func checkPublished() {
        guard host.offersEnabled() else { return }
        let path = host.publishedFile().path
        let mtime = (try? FileManager.default.attributesOfItem(atPath: path))?[.modificationDate] as? Date
        guard let mtime, mtime != publishedMTime else { return }
        publishedMTime = mtime
        guard let counts = readPublished() else { return }
        let ids = Set(counts.keys)
        let previous = publishedIDs
        publishedIDs = ids
        if let previous, !ids.subtracting(previous).isEmpty { scanFound(ids.subtracting(previous).sorted()) }
    }

    private func scanFound(_ ids: [String]) {
        guard host.offersEnabled(), newAccount == nil,
              let id = ids.first(where: { !answered.contains($0) }) else { return }
        let accounts = host.accounts
        Task { @MainActor in
            var counts: [String: Int]? = self.readPublished()
            if counts == nil {
                let data = await Task.detached(priority: .utility, operation: { accounts() }).value
                if let data, let list = (try? JSONSerialization.jsonObject(with: data) as? [String: Any])?["accounts"] as? [[String: Any]] {
                    var map: [String: Int] = [:]
                    for item in list { if let key = item["id"] as? String { map[key] = item["sessions"] as? Int ?? 0 } }
                    counts = map
                }
            }
            guard let counts, let own = counts[id] else { return }
            let most = counts.filter { $0.key != id }.map(\.value).max() ?? 0
            guard most - own > 0 else { return }
            self.newAccount = NewAccount(id: id, label: self.host.defaultName(id), count: most - own)
        }
    }

    public func bringChatsIn() {
        guard !bringingIn, newAccount != nil else { return }
        bringingIn = true
        let sync = host.sync
        Task { @MainActor in
            let copied = await Task.detached(priority: .utility, operation: { sync() }).value
            self.bringingIn = false
            if copied != nil {
                self.dismissNewAccount()
            } else {
                self.failure = .bringIn
                try? await Task.sleep(nanoseconds: Self.failureSeconds * 1_000_000_000)
                self.failure = nil
            }
        }
    }

    public func dismissNewAccount() {
        if let offer = newAccount {
            UserDefaults.standard.set(Array(answered.union([offer.id])).sorted(), forKey: host.answeredKey)
        }
        newAccount = nil
    }

    public func refreshIfStale() {
        guard host.enabled(), !listing, busy == .idle else { return }
        if let lastList, Date().timeIntervalSince(lastList) < Self.staleSeconds { return }
        listing = true
        let desktop = host.desktop
        Task { @MainActor in
            let data = await Task.detached(priority: .utility, operation: { desktop(["list"], 30) }).value
            let answer = Self.object(data)
            self.listing = false
            self.lastList = Date()
            if let answer, let desktop = answer["desktop"] as? [String: Any] {
                self.slots = Self.slots(from: desktop)
                let pending = (desktop["pending"] as? [String: Any]) != nil
                self.waitingForSignIn = pending
                if pending { self.pollWhileWaiting() }
            }
        }
    }

    private func pollWhileWaiting() {
        Task { @MainActor in
            try? await Task.sleep(nanoseconds: Self.waitingPollSeconds * 1_000_000_000)
            guard self.waitingForSignIn else { return }
            self.lastList = nil
            self.refreshIfStale()
        }
    }

    private static func object(_ data: Data?) -> [String: Any]? {
        guard let data else { return nil }
        return (try? JSONSerialization.jsonObject(with: data)) as? [String: Any]
    }

    nonisolated static func slots(from desktop: [String: Any]) -> [Slot] {
        (desktop["slots"] as? [[String: Any]] ?? []).compactMap { entry in
            guard let slot = entry["slot"] as? String, let label = entry["label"] as? String else {
                return nil
            }
            return Slot(slot: slot, label: label,
                        active: entry["active"] as? Bool ?? false,
                        current: entry["current"] as? Bool ?? entry["active"] as? Bool ?? false,
                        signedIn: entry["signed_in"] as? Bool ?? false,
                        account: entry["account"] as? String)
        }
    }

    public func switchTo(_ slot: String) {
        guard busy == .idle else { return }
        run(.switching(slot), arguments: ["switch", slot]) { $0["switch"] != nil }
    }

    public func add() {
        guard busy == .idle else { return }
        let taken = Set(slots.map(\.slot))
        let name = (2...).lazy.map { "account\($0)" }.first { !taken.contains($0) } ?? "account"
        run(.adding, arguments: ["add", name]) { answer in
            ((answer["add"] as? [String: Any])?["waiting_for_sign_in"] as? Bool) == true
        }
    }

    private func run(_ kind: Busy, arguments: [String], succeeded: @escaping ([String: Any]) -> Bool) {
        busy = kind
        failure = nil
        generation += 1
        let mine = generation
        let desktop = host.desktop
        Task { @MainActor in
            let data = await Task.detached(priority: .utility, operation: { desktop(arguments, 180) }).value
            let answer = Self.object(data)
            self.busy = .idle
            self.lastList = nil
            if let answer, succeeded(answer) {
                self.refreshIfStale()
            } else {
                let reason = (answer?["error"] as? String).flatMap { $0.isEmpty ? nil : $0 }
                self.failure = reason.map(Failure.reported) ?? (kind == .adding ? .add : .switching)
                try? await Task.sleep(nanoseconds: Self.failureSeconds * 1_000_000_000)
                if self.generation == mine { self.failure = nil }
                self.refreshIfStale()
            }
        }
    }
}
