import Foundation
import RightKitSystem

/// Asks once per newly found Claude account whether to bring chats into it, then does it.
@MainActor
public final class RightKitClaudeAccountOfferFlow {
    public struct Offer: Equatable, Sendable {
        public let id: String
        public let name: String
        public let count: Int
    }

    public enum Card: Equatable, Sendable {
        case ask(Offer)
        case working(Offer)
        case finished(Offer, succeeded: Bool)
    }

    public enum Choice: Sendable {
        case bringIn
        case keepApart
        /// Anything else the card offers, such as closing it.
        case other
    }

    public enum Event: Sendable {
        case offered(id: String, missing: Int)
        case declined(id: String)
        case finished(id: String, succeeded: Bool)
    }

    public struct Host {
        public var enabled: @MainActor () -> Bool
        /// The helper's account list as JSON.
        public var accounts: @Sendable () -> Data?
        /// Blocks; the number of records copied, or nil when it failed.
        public var sync: @Sendable () -> Int?
        /// Posted with `userInfo["new"]` when a scan finds accounts.
        public var foundNotification: Notification.Name
        public var answeredKey: String
        public var name: @MainActor (String) -> String
        public var blocked: @MainActor () -> Bool
        public var present: @MainActor (Card?) -> Bool
        public var record: @MainActor (Event) -> Void

        public init(
            enabled: @escaping @MainActor () -> Bool,
            accounts: @escaping @Sendable () -> Data?,
            sync: @escaping @Sendable () -> Int?,
            foundNotification: Notification.Name,
            answeredKey: String,
            name: @escaping @MainActor (String) -> String,
            blocked: @escaping @MainActor () -> Bool,
            present: @escaping @MainActor (Card?) -> Bool,
            record: @escaping @MainActor (Event) -> Void
        ) {
            self.enabled = enabled
            self.accounts = accounts
            self.sync = sync
            self.foundNotification = foundNotification
            self.answeredKey = answeredKey
            self.name = name
            self.blocked = blocked
            self.present = present
            self.record = record
        }
    }

    private static let resultSeconds: UInt64 = 8
    private static let retryDelays: [UInt64] = [5, 15, 45]

    private let host: Host
    private let slot: RightKitCardSlot<Card>
    private var observer: NSObjectProtocol?
    private var waiting: [Offer] = []

    public init(host: Host) {
        self.host = host
        slot = RightKitCardSlot(retriesWhenBlocked: true, blocked: host.blocked, present: host.present)
    }

    public var holdsScreen: Bool { slot.holdsScreen }
    public func redraw() { slot.redraw() }
    public func slotChanged() { slot.slotChanged() }

    public func start() {
        guard observer == nil else { return }
        observer = NotificationCenter.default.addObserver(
            forName: host.foundNotification, object: nil, queue: .main
        ) { [weak self] note in
            let found = note.userInfo?["new"] as? [String] ?? []
            MainActor.assumeIsolated { self?.found(found) }
        }
    }

    private var answered: Set<String> {
        Set(UserDefaults.standard.stringArray(forKey: host.answeredKey) ?? [])
    }

    private func remember(_ id: String) {
        UserDefaults.standard.set(Array(answered.union([id])).sorted(), forKey: host.answeredKey)
    }

    private func found(_ ids: [String]) {
        guard host.enabled() else { return }
        for id in ids where !answered.contains(id) { check(id, attempt: 0) }
    }

    private func check(_ id: String, attempt: Int) {
        let accounts = host.accounts
        Task { [weak self] in
            let data = await Task.detached(priority: .utility) { accounts() }.value
            self?.checked(id, attempt: attempt, data)
        }
    }

    /// The chats `id` is missing, `.wait` while it cannot take them yet.
    enum Verdict: Equatable {
        case unknown
        case wait
        case missing(Int)
    }

    nonisolated static func verdict(_ data: Data, account id: String) -> Verdict {
        guard let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let list = object["accounts"] as? [[String: Any]],
              let mine = list.first(where: { $0["id"] as? String == id }) else { return .unknown }
        guard mine["syncable"] as? Bool == true else { return .wait }
        let own = mine["sessions"] as? Int ?? 0
        let most = list.filter { $0["id"] as? String != id }.map { $0["sessions"] as? Int ?? 0 }.max() ?? 0
        return .missing(most - own)
    }

    private func checked(_ id: String, attempt: Int, _ data: Data?) {
        guard host.enabled(), !answered.contains(id), let data else { return }
        switch Self.verdict(data, account: id) {
        case .unknown:
            return
        case .wait:
            if attempt < Self.retryDelays.count {
                let delay = Self.retryDelays[attempt]
                DispatchQueue.main.asyncAfter(deadline: .now() + .seconds(Int(delay))) { [weak self] in
                    MainActor.assumeIsolated { self?.check(id, attempt: attempt + 1) }
                }
            }
        case .missing(let missing):
            guard missing > 0, !waiting.contains(where: { $0.id == id }) else { return }
            if case .ask(let shown)? = slot.card, shown.id == id { return }
            waiting.append(Offer(id: id, name: host.name(id), count: missing))
            host.record(.offered(id: id, missing: missing))
            next()
        }
    }

    private func next() {
        guard slot.card == nil, let offer = waiting.first else { return }
        waiting.removeFirst()
        slot.show(.ask(offer))
    }

    public func choose(_ choice: Choice) {
        guard let current = slot.card else { return }
        switch (current, choice) {
        case (.ask(let offer), .bringIn):
            remember(offer.id)
            bringIn(offer)
        case (.ask(let offer), .keepApart):
            remember(offer.id)
            host.record(.declined(id: offer.id))
            slot.withdraw()
            next()
        case (.ask, _):
            slot.withdraw()
            next()
        case (.working, _):
            break
        case (.finished, _):
            slot.withdraw()
            next()
        }
    }

    private func bringIn(_ offer: Offer) {
        slot.show(.working(offer))
        let sync = host.sync
        Task { [weak self] in
            let copied = await Task.detached(priority: .utility) { sync() }.value
            self?.finished(offer, copied)
        }
    }

    private func finished(_ offer: Offer, _ copied: Int?) {
        guard slot.card == .working(offer) else { return }
        let succeeded = copied != nil
        host.record(.finished(id: offer.id, succeeded: succeeded))
        slot.show(.finished(offer, succeeded: succeeded))
        slot.expire(after: Self.resultSeconds) { [weak self] in self?.next() }
    }
}
