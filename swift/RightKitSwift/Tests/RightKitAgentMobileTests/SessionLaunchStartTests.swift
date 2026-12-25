#if os(iOS) || os(macOS)
import Foundation
import RightKitAgentClient
import RightKitLLM
import RightKitStore
import Testing
@testable import RightKitAgentMobile

private struct FolderDrafts: ComposerDraftPersisting {
    let directory: URL
    private func url(_ scope: ComposerDraftScope) -> URL { directory.appendingPathComponent(scope.sessionID) }
    func load(scope: ComposerDraftScope) -> String? { try? String(contentsOf: url(scope), encoding: .utf8) }
    func save(_ text: String, scope: ComposerDraftScope) {
        try? text.write(to: url(scope), atomically: true, encoding: .utf8)
    }
    func remove(scope: ComposerDraftScope) { try? FileManager.default.removeItem(at: url(scope)) }
}

@MainActor
@Test func aLaunchOpensWithItsDraftAndItsRecordsSettings() throws {
    let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
    try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(at: folder) }
    let sessions = AgentSessionStore<TranscriptMessage, UsageState>(
        labels: .init(
            untitled: "", newerVersion: "", unreadable: { $0 }, backupFailed: { $0 }, saveFailed: { $0 }),
        fileURL: folder.appendingPathComponent("sessions.json"))
    let account = ProviderAccount(
        label: "Provider", wireProtocol: .anthropic, baseURL: "https://example.invalid", model: "m")
    let record = sessions.create(
        workspaceId: "w", providerAccountId: account.id, model: "m", reasoningEffort: "high")
    let drafts = ComposerDraftStore(persistence: FolderDrafts(directory: folder))
    drafts.save("half typed", scope: ComposerDraftScope(daemonID: "d", sessionID: record.id))
    let launch = AgentSessionLaunch(
        account: account, model: "m", apiKey: "key", tinyFishAPIKey: nil, githubToken: nil, cloudflare: nil,
        record: record, workspace: folder, workspaceTrust: "trusted", mcpServers: [])

    func start(removedModelID: String) -> AgentConversationStart {
        launch.conversationStart(
            removedAccountID: "removed", removedModelID: removedModelID, removedMessage: "gone",
            sessions: sessions, drafts: drafts,
            draftScope: { ComposerDraftScope(daemonID: "d", sessionID: $0) },
            cloudflare: nil, lockGate: nil,
            launch: { _ in throw CancellationError() })
    }
    let runnable = start(removedModelID: "old")
    #expect(runnable.draft == "half typed")
    #expect(runnable.providerLabel == "Provider")
    #expect(runnable.model == "m")
    #expect(runnable.refusal == nil)
    #expect(start(removedModelID: "m").refusal == "gone")

    let configuration = launch.engineConfiguration(bundledSkillsDir: "skills", budgetCeilingKey: "unset.ceiling")
    #expect(configuration.sessionId == record.id)
    #expect(configuration.provider.reasoningEffort == "high")
    #expect(configuration.provider.apiKey == "key")
    #expect(configuration.webSearch == nil)
    #expect(configuration.workspaceTrust == "trusted")
    #expect(configuration.bundledSkillsDir == "skills")
}

@MainActor
@Test func anOrchestratorChoiceReachesTheChatOnlyWhenRoutingTakesIt() async throws {
    let suite = "rightkit.tests.orchestrator.\(UUID().uuidString)"
    let defaults = try #require(UserDefaults(suiteName: suite))
    defer { defaults.removePersistentDomain(forName: suite) }
    let routing = RoleModelRoutingStore<String>(defaultsKey: "routing", defaults: defaults)
    var applied = 0
    for account in [nil, "removed"] {
        await AgentOrchestratorChoice.choose(
            "m", accountID: account, removedAccountID: "removed", routing: routing) { applied += 1 }
    }
    #expect(applied == 0)
    await AgentOrchestratorChoice.choose(
        "m", accountID: "a", removedAccountID: "removed", routing: routing) { applied += 1 }
    #expect(applied == 1)
}
#endif
