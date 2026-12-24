// The conversation host of a phone or tablet: idle timer, app state, haptics and local notifications.
#if os(iOS)
import RightKitDiagnostics
import RightKitNotifications
import UIKit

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
                let effects = signal.effects
                if effects.requestsNotificationPermission {
                    Task { _ = await notifier.requestAuthorizationIfNeeded() }
                }
                if let haptic = effects.haptic { playHaptic(haptic) }
                if let milestone = effects.milestone { recordMilestone(milestone) }
            },
            keepScreenAwake: { UIApplication.shared.isIdleTimerDisabled = $0 },
            isAppActive: { UIApplication.shared.applicationState == .active },
            notify: { sessionID, title, notice in
                await notifier.notify(
                    session: sessionID, name: title, kind: notice == .needsInput ? .needsInput : .turnCompleted
                )
            }
        )
    }
}
#endif
