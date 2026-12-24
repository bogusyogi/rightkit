#if os(macOS)
import Foundation
import RightKitEngineClient
import RightKitSystem

/// Takes the engine's next duty alert and holds it until the host could show it.
@MainActor
public final class DutyAlertWatch {
    public struct Alert: Equatable, Sendable {
        public let title: String
        public let urgent: Bool
    }

    private let engine: HostEngineLink
    private let enabled: @MainActor () -> Bool
    private let show: @MainActor (Alert) -> Bool
    private let withdraw: @MainActor () -> Void
    private let loop: RightKitPollLoop
    private var pending: Alert?

    public init(
        engine: HostEngineLink, interval: TimeInterval, tolerance: TimeInterval,
        enabled: @escaping @MainActor () -> Bool, show: @escaping @MainActor (Alert) -> Bool,
        withdraw: @escaping @MainActor () -> Void
    ) {
        self.engine = engine
        self.enabled = enabled
        self.show = show
        self.withdraw = withdraw
        loop = RightKitPollLoop(every: interval, tolerance: tolerance)
    }

    public func start() {
        loop.start { [weak self] in self?.probe() }
    }

    public func stop() {
        loop.stop()
        pending = nil
        withdraw()
    }

    private func probe() {
        guard enabled() else { return }
        if let pending {
            deliver(pending)
            return
        }
        guard engine.isAvailable else { return }
        loop.run { [weak self] in await self?.take() }
    }

    private func take() async {
        guard let alert = await engine.reply("duty.alert_next")?["alert"] as? [String: Any],
              alert["itemId"] is String
        else { return }
        deliver(Alert(title: alert["title"] as? String ?? "", urgent: alert["urgent"] as? Bool == true))
    }

    private func deliver(_ alert: Alert) {
        pending = show(alert) ? nil : alert
    }
}
#endif
