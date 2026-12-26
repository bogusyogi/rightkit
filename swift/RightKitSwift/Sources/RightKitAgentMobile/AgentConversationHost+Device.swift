#if !os(watchOS)
// The conversation host of a phone or tablet: idle timer, app state, haptics and local notifications.
import RightKitDiagnostics
import RightKitNotifications
#if os(iOS)
import UIKit
#endif

extension AgentConversationSignalEffects {
    /// Does what a moment asks, and nothing it does not ask.
    @MainActor
    func perform(
        requestPermission: @MainActor () -> Void,
        playHaptic: @MainActor (AgentConversationHaptic) -> Void,
        recordMilestone: @MainActor (FunnelStep) -> Void
    ) {
        if requestsNotificationPermission { requestPermission() }
        if let haptic { playHaptic(haptic) }
        if let milestone { recordMilestone(milestone) }
    }
}

extension AgentConversationNotice {
    var notificationKind: SessionNotificationKind {
        switch self {
        case .turnCompleted: .turnCompleted
        case .needsInput: .needsInput
        }
    }
}

#if os(iOS)
extension AgentConversationHost {
    public static func device(
        labels: AgentConversationLabels,
        runtimeBridge: LocalRuntimeBridge,
        notifier: SessionNotifier,
        playHaptic: @escaping @MainActor @Sendable (AgentConversationHaptic) -> Void,
        recordMilestone: @escaping @MainActor @Sendable (FunnelStep) -> Void
    ) -> AgentConversationHost {
        AgentConversationHost(
            labels: labels,
            runtimeBridge: runtimeBridge,
            signal: { signal in
                signal.effects.perform(
                    requestPermission: { Task { _ = await notifier.requestAuthorizationIfNeeded() } },
                    playHaptic: playHaptic,
                    recordMilestone: recordMilestone
                )
            },
            keepScreenAwake: { UIApplication.shared.isIdleTimerDisabled = $0 },
            isAppActive: { UIApplication.shared.applicationState == .active },
            notify: { sessionID, title, notice in
                await notifier.notify(session: sessionID, name: title, kind: notice.notificationKind)
            }
        )
    }
}
#endif
#endif
