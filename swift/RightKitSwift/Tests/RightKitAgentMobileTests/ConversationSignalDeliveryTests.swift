import RightKitDiagnostics
import RightKitNotifications
import Testing
@testable import RightKitAgentMobile

@MainActor
private func delivered(_ signal: AgentConversationSignal) -> [String] {
    var done: [String] = []
    signal.effects.perform(
        requestPermission: { done.append("permission") },
        playHaptic: { done.append("haptic \($0)") },
        recordMilestone: { done.append("milestone \($0)") })
    return done
}

@MainActor
@Test func aSignalAsksForExactlyWhatItsMomentNeeds() {
    #expect(delivered(.sessionStarted) == ["permission", "milestone \(FunnelStep.firstSessionStarted)"])
    #expect(delivered(.messageSent) == ["haptic send", "milestone \(FunnelStep.firstMessageSent)"])
    #expect(delivered(.turnCompleted) == ["haptic turnCompleted"])
    #expect(delivered(.errorShown) == ["haptic error"])
    #expect(delivered(.approvalRequested) == ["haptic approvalRequested"])
}

@Test func aNoticePostsTheNotificationOfItsKind() {
    #expect(AgentConversationNotice.needsInput.notificationKind == .needsInput)
    #expect(AgentConversationNotice.turnCompleted.notificationKind == .turnCompleted)
}
