#if os(macOS)
import Foundation
import RightKitEngineClient
import RightKitSystem

/// Asks the owner about messages a paired phone wants to send, oldest first, one card at a time. An
/// answer that did not reach the engine puts its message back in the queue.
@MainActor
public final class PhoneAskFlow {
    public struct Ask: Equatable, Sendable {
        public let id: String
        public let deviceName: String
        public let chatName: String
        public let preview: String
        let createdMs: Double

        init?(_ row: [String: Any]) {
            guard let id = row["askId"] as? String, !id.isEmpty else { return nil }
            self.id = id
            deviceName = row["deviceName"] as? String ?? ""
            chatName = row["chatName"] as? String ?? ""
            preview = row["preview"] as? String ?? ""
            createdMs = (row["createdAtMs"] as? NSNumber)?.doubleValue ?? 0
        }
    }

    public struct Card: Equatable, Sendable {
        public let ask: Ask
        /// How many wait behind this one.
        public let more: Int
    }

    public enum Choice: Sendable {
        case allow(String)
        case decline(String)
        case dismiss
    }

    private let engine: HostEngineLink
    private let blocked: @MainActor () -> Bool
    private let announce: @MainActor (Ask) -> Void
    private let slot: RightKitCardSlot<Card>
    private let loop: RightKitPollLoop
    private var asks: [Ask] = []
    private var settled: Set<String> = []
    private var busy: Set<String> = []
    private var announced: Set<String> = []

    /// `announce` runs once for each new ask.
    public init(
        engine: HostEngineLink, interval: TimeInterval, tolerance: TimeInterval,
        blocked: @escaping @MainActor () -> Bool, announce: @escaping @MainActor (Ask) -> Void,
        present: @escaping @MainActor (Card?) -> Bool
    ) {
        self.engine = engine
        self.blocked = blocked
        self.announce = announce
        slot = RightKitCardSlot(retryAfter: nil, retriesWhenBlocked: false, blocked: { false }, present: present)
        loop = RightKitPollLoop(every: interval, tolerance: tolerance)
    }

    public func start() {
        guard !loop.isRunning else { return }
        loop.start { [weak self] in self?.probe() }
        probe()
    }

    public func stop() {
        loop.stop()
        asks = []
        slot.withdraw()
    }

    public var holdsScreen: Bool { slot.holdsScreen }

    public func slotChanged() { slot.slotChanged() }

    public func choose(_ choice: Choice) {
        switch choice {
        case .allow(let id): answer(id, allow: true)
        case .decline(let id): answer(id, allow: false)
        case .dismiss:
            guard slot.holdsScreen, let id = slot.card?.ask.id else { return }
            settled.insert(id)
            presentCurrent()
        }
    }

    private func probe() {
        guard engine.isAvailable else { return }
        loop.run { [weak self] in await self?.refresh() }
    }

    private func refresh() async {
        guard let rows = await engine.reply("device.phone.asks")?["asks"] as? [[String: Any]] else { return }
        let live = rows.compactMap(Ask.init)
        let ids = Set(live.map(\.id))
        settled.formIntersection(ids)
        announced.formIntersection(ids)
        asks = live.filter { !settled.contains($0.id) }.sorted { $0.createdMs < $1.createdMs }
        for ask in asks where announced.insert(ask.id).inserted { announce(ask) }
        presentCurrent()
    }

    private func presentCurrent() {
        let waiting = asks.filter { !busy.contains($0.id) && !settled.contains($0.id) }
        guard let first = waiting.first else {
            slot.withdraw()
            return
        }
        guard !blocked(), !slot.holdsScreen || slot.card?.ask.id != first.id else { return }
        slot.show(Card(ask: first, more: waiting.count - 1))
    }

    private func answer(_ id: String, allow: Bool) {
        busy.insert(id)
        presentCurrent()
        Task { [weak self, engine] in
            let body = (try? JSONSerialization.data(withJSONObject: ["askId": id, "allow": allow])) ?? Data("{}".utf8)
            let answered = (try? await engine.call("device.phone.answer", params: body)) != nil
            guard let self else { return }
            self.busy.remove(id)
            if answered { self.settled.insert(id) }
            self.presentCurrent()
        }
    }
}
#endif
