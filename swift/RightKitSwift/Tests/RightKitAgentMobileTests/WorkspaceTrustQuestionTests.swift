#if os(iOS) || os(macOS)
import Foundation
import RightKitFS
import Testing
@testable import RightKitAgentMobile

private let general = "app://general-chat"

@MainActor
private func emptyDecisions() throws -> LocalWorkspaceTrustStore {
    LocalWorkspaceTrustStore(defaults: try #require(UserDefaults(suiteName: "trust-\(UUID().uuidString)")))
}

@MainActor
private func asked(
    _ question: WorkspaceTrustQuestion, _ project: LocalWorkspace, _ decisions: LocalWorkspaceTrustStore
) async -> Task<Bool, Never> {
    let start = Task { await question.settle(project, generalChatSource: general, decisions: decisions) }
    for _ in 0..<1000 where question.workspace == nil { await Task.yield() }
    return start
}

@MainActor
@Test func closingTheTrustQuestionWithoutChoosingBlocksTheStartAndRecordsNothing() async throws {
    let decisions = try emptyDecisions()
    let question = WorkspaceTrustQuestion()
    let project = LocalWorkspace(id: "p", name: "p", relativePath: "p")
    for _ in 0..<2 {
        let start = await asked(question, project, decisions)
        #expect(question.workspace == project)
        question.close()
        #expect(await start.value == false)
        #expect(decisions.decision(for: project.id) == nil)
        #expect(!decisions.isTrusted(project.id))
    }
}

@MainActor
@Test func aChosenTrustDecisionLetsTheSessionStartAndIsNotAskedAgain() async throws {
    let decisions = try emptyDecisions()
    let question = WorkspaceTrustQuestion()
    let project = LocalWorkspace(id: "p", name: "p", relativePath: "p")
    let start = await asked(question, project, decisions)
    decisions.record(LocalWorkspaceTrustStore.untrusted, for: project.id)
    question.close()
    #expect(await start.value)
    #expect(await question.settle(project, generalChatSource: general, decisions: decisions))
    #expect(question.workspace == nil)
}

@MainActor
@Test func generalChatIsNeverAskedAboutAndStaysUntrusted() async throws {
    let decisions = try emptyDecisions()
    let question = WorkspaceTrustQuestion()
    let chat = LocalWorkspace(id: "g", name: "General Chat", relativePath: "g", source: general)
    #expect(await question.settle(chat, generalChatSource: general, decisions: decisions))
    #expect(question.workspace == nil)
    #expect(!decisions.isTrusted(chat.id))
}

@MainActor
@Test func anOpenTrustQuestionIsNeverReplaced() async throws {
    let decisions = try emptyDecisions()
    let question = WorkspaceTrustQuestion()
    let first = LocalWorkspace(id: "first", name: "first", relativePath: "first")
    let second = LocalWorkspace(id: "second", name: "second", relativePath: "second")
    let start = await asked(question, first, decisions)

    let other = await question.settle(second, generalChatSource: general, decisions: decisions)
    #expect(!other)
    #expect(question.workspace?.id == first.id)

    decisions.record(LocalWorkspaceTrustStore.untrusted, for: first.id)
    question.close()
    #expect(await start.value)
}

@MainActor
@Test func aSecondAskForTheSameProjectJoinsTheOpenQuestion() async throws {
    let decisions = try emptyDecisions()
    let question = WorkspaceTrustQuestion()
    let project = LocalWorkspace(id: "p", name: "p", relativePath: "p")
    let first = await asked(question, project, decisions)
    let second = Task { await question.settle(project, generalChatSource: general, decisions: decisions) }
    for _ in 0..<100 { await Task.yield() }
    #expect(question.workspace?.id == project.id)

    decisions.record(LocalWorkspaceTrustStore.trusted, for: project.id)
    question.close()
    #expect(await first.value)
    #expect(await second.value)
}
#endif
