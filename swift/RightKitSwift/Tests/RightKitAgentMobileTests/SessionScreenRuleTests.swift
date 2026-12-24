import Foundation
import RightKitAgentClient
import Testing
@testable import RightKitAgentMobile

@MainActor
@Test func onlyARunningTurnShowsAsBusy() {
    #expect(AgentSessionScreenRules.isActivityBusy(.running))
    #expect(!AgentSessionScreenRules.isActivityBusy(.ready))
    #expect(!AgentSessionScreenRules.isActivityBusy(.starting))
    #expect(!AgentSessionScreenRules.isActivityBusy(.failed("x")))
}

@MainActor
@Test func aChangedConversationTakesTheActivityAndOnlyASavedOneLoadsItsDraft() {
    var steps: [String] = []
    AgentSessionScreenRules.conversationChanged(
        to: "s", rebind: { steps.append("rebind \($0 ?? "none")") }, loadDraft: { steps.append("draft \($0)") },
        publish: { steps.append("publish") })
    #expect(steps == ["rebind s", "draft s", "publish"])
    steps = []
    AgentSessionScreenRules.conversationChanged(
        to: nil, rebind: { steps.append("rebind \($0 ?? "none")") }, loadDraft: { steps.append("draft \($0)") },
        publish: { steps.append("publish") })
    #expect(steps == ["rebind none"])
}

@MainActor
@Test func retryIsOfferedOnlyForAnOpenChatStillInTheLibrary() {
    let file = FileManager.default.temporaryDirectory.appendingPathComponent("\(UUID().uuidString)/sessions.json")
    defer { try? FileManager.default.removeItem(at: file.deletingLastPathComponent()) }
    let sessions = AgentSessionStore<TranscriptMessage, UsageState>(
        labels: .init(
            untitled: "", newerVersion: "", unreadable: { $0 }, backupFailed: { $0 }, saveFailed: { $0 }),
        fileURL: file)
    let record = sessions.create(workspaceId: "w", providerAccountId: "a", model: "m")
    #expect(AgentSessionScreenRules.retryableRecord(currentSessionID: record.id, sessions: sessions)?.id == record.id)
    #expect(AgentSessionScreenRules.retryableRecord(currentSessionID: nil, sessions: sessions) == nil)
    #expect(AgentSessionScreenRules.retryableRecord(currentSessionID: "gone", sessions: sessions) == nil)
}

#if os(iOS) || os(macOS)
@MainActor
@Test func onlyWhatThePersonSaidCanBePinned() {
    for role in [MessageRole.user, .assistant, .tool, .approval, .error] {
        let message = TranscriptMessage(id: "m", role: role, text: "t")
        #expect(AgentSessionScreenModel.pinnable(message) == (role == .user))
    }
}
#endif
