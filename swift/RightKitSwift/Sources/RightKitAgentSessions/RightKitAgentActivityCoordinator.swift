import Combine
import Foundation

/// Runs the monitors the user has enabled and publishes each provider's sessions, its own monitor's
/// merged with those other sources add.
@MainActor
public final class RightKitAgentActivityCoordinator {
    private let monitors: [String: any RightKitAgentActivityMonitor]
    private let onSessions: (String, [RightKitAgentSession]) -> Void
    /// Called after a provider's last busy session stopped being busy.
    private let onIdle: (String) -> Void
    private var busyIDs: Set<String> = []
    private var subscriptions: [String: AnyCancellable] = [:]
    private var enabledIDs: Set<String> = []
    private var nativeSessions: [String: [RightKitAgentSession]] = [:]
    private var supplementalSessions: [String: [String: [RightKitAgentSession]]] = [:]
    public private(set) var activeIDs: Set<String> = []

    public init(monitors: [String: any RightKitAgentActivityMonitor],
                onSessions: @escaping (String, [RightKitAgentSession]) -> Void,
                onIdle: @escaping (String) -> Void = { _ in }) {
        self.monitors = monitors
        self.onSessions = onSessions
        self.onIdle = onIdle
    }

    public var isBusy: Bool {
        enabledIDs.contains { id in
            let native = activeIDs.contains(id) ? monitors[id]?.sessions ?? [] : []
            let supplemental = supplementalSessions[id]?.values.flatMap { $0 } ?? []
            return (native + supplemental).contains { $0.state == .busy }
        }
    }

    public func setEnabled(_ enabled: Set<String>) {
        let disabled = enabledIDs.subtracting(enabled)
        enabledIDs = enabled

        let wanted = enabled.intersection(monitors.keys)
        for id in activeIDs.subtracting(wanted) {
            activeIDs.remove(id)
            subscriptions.removeValue(forKey: id)?.cancel()
            monitors[id]?.stop()
            nativeSessions.removeValue(forKey: id)
        }
        for id in disabled {
            supplementalSessions.removeValue(forKey: id)
            hand(id, [])
        }
        for id in wanted.subtracting(activeIDs) {
            guard let monitor = monitors[id] else { continue }
            activeIDs.insert(id)
            subscriptions[id] = monitor.sessionsPublisher
                .receive(on: RunLoop.main)
                .sink { [weak self] sessions in
                    guard let self, self.activeIDs.contains(id) else { return }
                    self.nativeSessions[id] = sessions
                    self.publish(id)
                }
            monitor.start()
        }
    }

    /// The enabled set, or nothing while the person has watching off.
    public func setEnabled(_ enabled: Set<String>, watching: Bool) {
        setEnabled(watching ? enabled : [])
    }

    public func setSupplementalSessions(providerID: String, source: String,
                                        sessions: [RightKitAgentSession]) {
        guard enabledIDs.contains(providerID) else { return }
        supplementalSessions[providerID, default: [:]][source] = sessions
        publish(providerID)
    }

    public func stop() { setEnabled([]) }

    private func publish(_ id: String) {
        guard enabledIDs.contains(id) else { return }
        hand(id, mergedSessions(for: id))
    }

    private func hand(_ id: String, _ sessions: [RightKitAgentSession]) {
        onSessions(id, sessions)
        if sessions.contains(where: { $0.state == .busy }) {
            busyIDs.insert(id)
        } else if busyIDs.remove(id) != nil {
            onIdle(id)
        }
    }

    private func mergedSessions(for id: String) -> [RightKitAgentSession] {
        let supplemental = supplementalSessions[id]?.values.flatMap { $0 } ?? []
        return (nativeSessions[id, default: []] + supplemental)
            .sorted { $0.since == $1.since ? $0.id < $1.id : $0.since > $1.since }
    }
}
