#if os(iOS) || os(macOS)
import RightKitAgentClient
import Testing
@testable import RightKitAgentMobile

@Test func aSubagentLineShowsSpendOverBudgetOrTheBudgetAlone() {
    let both = SubagentProgress(role: "r", spentMicroUsd: 1_000_000, budgetMicroUsd: 2_000_000)
    let budget = SubagentProgress(role: "r", budgetMicroUsd: 2_000_000)
    #expect(both.spendSummary { "budget \($0)" } == "$1.0000 / $2.0000")
    #expect(budget.spendSummary { "budget \($0)" } == "budget $2.0000")
    #expect(SubagentProgress(role: "r").spendSummary { "budget \($0)" } == nil)
}

@Test func aSessionRouteOpensTheSessionLinkWithoutItsId() {
    #expect(AgentSessionLink(.session(id: "a")) == .session)
    #expect(AgentSessionLink(.localGit(ref: "p")) == .git(ref: "p"))
}

@Test func onlyTheFirstSessionAsksForNotifications() {
    #expect(AgentConversationSignal.sessionStarted.effects.requestsNotificationPermission)
    #expect(!AgentConversationSignal.messageSent.effects.requestsNotificationPermission)
    #expect(AgentConversationSignal.errorShown.effects.haptic == .error)
}
#endif
