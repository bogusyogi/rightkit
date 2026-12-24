#if os(macOS)
import Foundation
import RightKitEngineClient
import RightKitSystem

/// Follows what waits for the owner's approval: chat unlocks go to the unlock prompt, other requests
/// are announced once each, and commands waiting for the owner's phone get one card that can cancel them.
@MainActor
public final class RemoteApprovalWatch {
    public struct Notice: Equatable, Sendable {
        public let id: String
        public let origin: String
        public let summary: String
    }

    public struct Waiting: Equatable, Sendable {
        public let id: String
        public let summary: String
        public let requester: String
        public let ageSeconds: Int

        /// The whole minutes it has waited, nil under one.
        public var waitedMinutes: Int? { ageSeconds < 60 ? nil : ageSeconds / 60 }
    }

    public struct Host {
        let enabled: @MainActor () -> Bool
        /// Runs before each read, also while alerts are off.
        let beforeRead: @MainActor () -> Void
        let unlocks: @MainActor ([ChatUnlockRequest]) -> Void
        /// Announces the requests not announced yet, with the number waiting in all; answers whether it is shown.
        let announce: @MainActor ([Notice], Int) -> Bool
        let withdraw: @MainActor () -> Void
        let blocked: @MainActor () -> Bool
        let present: @MainActor ([Waiting]?) -> Bool

        public init(
            enabled: @escaping @MainActor () -> Bool, beforeRead: @escaping @MainActor () -> Void,
            unlocks: @escaping @MainActor ([ChatUnlockRequest]) -> Void,
            announce: @escaping @MainActor ([Notice], Int) -> Bool, withdraw: @escaping @MainActor () -> Void,
            blocked: @escaping @MainActor () -> Bool, present: @escaping @MainActor ([Waiting]?) -> Bool
        ) {
            self.enabled = enabled
            self.beforeRead = beforeRead
            self.unlocks = unlocks
            self.announce = announce
            self.withdraw = withdraw
            self.blocked = blocked
            self.present = present
        }
    }

    private let engine: HostEngineLink
    private let maxAge: TimeInterval
    private let host: Host
    private let slot: RightKitCardSlot<[Waiting]>
    private let loop: RightKitPollLoop
    private var dismissed: Set<String> = []
    private var announced: Set<String> = []
    private var onCard: Set<String> = []

    /// Requests older than `maxAge` seconds are left out.
    public init(engine: HostEngineLink, interval: TimeInterval, maxAge: TimeInterval, host: Host) {
        self.engine = engine
        self.maxAge = maxAge
        self.host = host
        slot = RightKitCardSlot(retryAfter: nil, retriesWhenBlocked: false, blocked: host.blocked, present: host.present)
        loop = RightKitPollLoop(every: interval, tolerance: interval / 5)
    }

    public func start() {
        loop.start { [weak self] in self?.probe() }
        probe()
    }

    public func stop() {
        loop.stop()
        switchedOff()
    }

    public var holdsScreen: Bool { slot.holdsScreen }

    public func slotChanged() { slot.slotChanged() }

    private func switchedOff() {
        slot.withdraw()
        guard !announced.isEmpty || !onCard.isEmpty else { return }
        announced = []
        onCard = []
        host.withdraw()
    }

    private func probe() {
        let alertsOn = host.enabled()
        if !alertsOn { switchedOff() }
        guard engine.isAvailable else { return }
        loop.run { [weak self] in
            await self?.refresh(alertsOn: alertsOn)
            await self?.refreshWaiting(alertsOn: alertsOn)
        }
    }

    private func refresh(alertsOn: Bool) async {
        host.beforeRead()
        guard let rows = await engine.reply("remote.approvals.pending")?["items"] as? [[String: Any]] else { return }
        let now = Date().timeIntervalSince1970
        var unlocks: [ChatUnlockRequest] = []
        var notices: [Notice] = []
        for row in rows {
            guard row["state"] as? String == "pending", let id = row["id"] as? String else { continue }
            if let created = (row["created"] as? NSNumber)?.doubleValue, created > 0, now - created > maxAge { continue }
            let summary = row["summary"] as? String ?? ""
            if row["scope"] as? String == "unlock" && row["kind"] as? String == "session" {
                unlocks.append(ChatUnlockRequest(id: id, digest: row["digest"] as? String ?? "",
                                                 client: row["client"] as? String ?? "", summary: summary))
            } else {
                notices.append(Notice(id: id, origin: row["origin"] as? String ?? "", summary: summary))
            }
        }
        host.unlocks(unlocks)
        guard alertsOn else { return }
        let ids = Set(notices.map(\.id))
        announced.formIntersection(ids)
        if !onCard.isEmpty, onCard.isDisjoint(with: ids) {
            onCard = []
            host.withdraw()
        }
        let fresh = notices.filter { !announced.contains($0.id) }
        guard !fresh.isEmpty else { return }
        if host.announce(fresh, notices.count) {
            announced.formUnion(fresh.map(\.id))
            onCard = ids
        }
    }

    private func refreshWaiting(alertsOn: Bool) async {
        var rows: [Waiting] = []
        if alertsOn {
            guard let items = await engine.reply("admin.pending")?["requests"] as? [[String: Any]] else { return }
            rows = items.compactMap { row in
                guard row["state"] as? String == "pending", let id = row["id"] as? String, !id.isEmpty else { return nil }
                return Waiting(id: id, summary: row["summary"] as? String ?? "",
                               requester: row["requester"] as? String ?? "",
                               ageSeconds: Int(((row["ageMs"] as? NSNumber)?.doubleValue ?? 0) / 1000))
            }
        }
        dismissed.formIntersection(rows.map(\.id))
        let open = rows.filter { !dismissed.contains($0.id) }
        if open.isEmpty {
            slot.withdraw()
        } else if !slot.holdsScreen || slot.card?.map(\.id) != open.map(\.id) {
            slot.show(open)
        }
    }

    /// The card was answered: it goes away for good, and `cancel` also withdraws the commands.
    public func choose(cancel: Bool) {
        guard let shown = slot.card else { return }
        dismissed.formUnion(shown.map(\.id))
        slot.withdraw()
        guard cancel else { return }
        Task { [engine] in
            for request in shown {
                _ = await engine.value("admin.pending", ["op": "cancel", "id": request.id])
            }
        }
    }
}
#endif
