#if os(iOS) || os(macOS)
import Foundation
import RightKitAgentClient
import RightKitFS
import RightKitGitHub
import Testing
@testable import RightKitAgentMobile

private func git(answering json: String) -> LocalGitService {
    LocalGitService(
        engine: LocalGitEngine(execute: { _ in strdup(json) }, release: { free($0) }), runtimeDirectory: ".agent/")
}

private func withDefaults(_ body: (UserDefaults) throws -> Void) throws {
    let suite = "rightkit.tests.agent-mobile.\(UUID().uuidString)"
    let defaults = try #require(UserDefaults(suiteName: suite))
    defer { defaults.removePersistentDomain(forName: suite) }
    try body(defaults)
}

@Test func anUnknownPermissionModeAsksAndAMissingOneIsTheStandard() {
    #expect(AgentPermissionMode.stored("plan") == .plan)
    #expect(AgentPermissionMode.stored("later") == .ask)
    #expect(AgentPermissionMode.stored(nil) == .standard)
    #expect(AgentPermissionMode.allCases.filter(\.isDangerous) == [.bypass])
}

@Test func auditEventsReadBothNamesAndFallBack() throws {
    func event(_ json: String) throws -> LocalAuditEvent.Event {
        try JSONDecoder().decode(LocalAuditEvent.self, from: Data(json.utf8)).event
    }
    #expect(try event(#"{"recordedAtMs":1,"kind":"toolCall","toolName":"sh"}"#) == .toolCall(tool: "sh", succeeded: true))
    #expect(try event(#"{"recordedAtMs":1,"kind":"toolInvoked","ok":false}"#) == .toolCall(tool: nil, succeeded: false))
    #expect(
        try event(#"{"recordedAtMs":1,"kind":"approvalResolved","approved":true}"#)
            == .toolApproval(tool: nil, outcome: .approved))
    #expect(try event(#"{"recordedAtMs":1,"kind":"toolApproval"}"#) == .toolApproval(tool: nil, outcome: .denied))
    #expect(
        try event(#"{"recordedAtMs":1,"kind":"toolApproval","outcome":"timedOut","approved":true}"#)
            == .toolApproval(tool: nil, outcome: .reported("timedOut")))
    #expect(try event(#"{"recordedAtMs":1,"kind":"compactionOccurred"}"#) == .contextCompacted(dropped: 0))
    #expect(try event(#"{"recordedAtMs":1,"kind":"other"}"#) == .unknown(kind: "other"))
}

@Test func aBlankNarrationIsNone() {
    func narration(_ text: String?) -> String? {
        LocalDiffWalkthroughHunk(id: "1", header: "@@", diff: "", narration: text).narration
    }
    #expect(narration(" \n") == nil)
    #expect(narration(" Renames it.") == " Renames it.")
}

@Test func aZeroCeilingIsNone() throws {
    try withDefaults { defaults in
        #expect(AgentRunBudget.ceiling(forKey: "c", defaults: defaults) == nil)
        AgentRunBudget.setCeiling(" 2.5 ", forKey: "c", defaults: defaults)
        #expect(AgentRunBudget.ceiling(forKey: "c", defaults: defaults) == 2.5)
        AgentRunBudget.setCeiling("0", forKey: "c", defaults: defaults)
        #expect(AgentRunBudget.ceiling(forKey: "c", defaults: defaults) == nil)
        #expect(AgentRunBudget.ceilingText(forKey: "c", defaults: defaults).isEmpty)
    }
}

@MainActor @Test func sessionsAreFoundByIdWhateverTheirAge() {
    let file = FileManager.default.temporaryDirectory.appendingPathComponent("\(UUID().uuidString)/sessions.json")
    defer { try? FileManager.default.removeItem(at: file.deletingLastPathComponent()) }
    let store = AgentSessionStore<TranscriptMessage, UsageState>(
        labels: .init(
            untitled: "", newerVersion: "", unreadable: { $0 }, backupFailed: { $0 }, saveFailed: { $0 }),
        fileURL: file)
    let ids = (0..<30).map { _ in store.create(workspaceId: "w", providerAccountId: "a", model: "m").id }
    #expect(store.records(ids: [ids[29], "gone", ids[0]]).map(\.id) == [ids[29], ids[0]])
}

@MainActor @Test func aCloneRecordsItsRemoteAndGeneralChatsAreNoProject() async throws {
    let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    let suite = "rightkit.tests.agent-mobile.\(UUID().uuidString)"
    let defaults = try #require(UserDefaults(suiteName: suite))
    defer {
        try? FileManager.default.removeItem(at: root)
        defaults.removePersistentDomain(forName: suite)
    }
    let workspaces = LocalWorkspaceStore(
        defaultsKey: "w", unavailableRoot: root, resolveRoot: { root }, defaults: defaults)
    let general = try #require(workspaces.generalWorkspace(named: "General", source: "general"))
    let model = LocalGitCloneModel(
        git: git(answering: #"{"ok":true,"value":{"branch":"main","clean":true,"entries":[],"branches":["main"]}}"#))
    let cloned = await model.cloneIntoNewWorkspace(
        remoteURL: "https://example.com/a/b.git", workspaces: workspaces, named: { "b" },
        creationFailureMessage: "", token: { "t" })
    #expect(cloned?.source == "https://example.com/a/b.git")
    #expect(workspaces.projects(excludingSource: "general").map(\.id) == [cloned?.id].compactMap { $0 })
    #expect(workspaces.workspace(linkedAs: general.id, excludingSource: "general") == nil)
}

@MainActor @Test func aMergeStartsOnlyWhenNoneIsUnderWay() async {
    let root = URL(fileURLWithPath: "/")
    let idle = LocalGitConflictModel(root: root, git: git(answering: ""))
    #expect(idle.canStart(branch: "main", authorName: "A", authorEmail: "a@b.c"))
    #expect(!idle.canStart(branch: "", authorName: "A", authorEmail: "a@b.c"))
    #expect(!idle.canStart(branch: "main", authorName: " ", authorEmail: "a@b.c"))

    let rebasing = LocalGitConflictModel(
        root: root, git: git(answering: #"{"ok":true,"value":{"state":"rebase","conflicts":[]}}"#))
    await rebasing.load()
    #expect(rebasing.isRebasing)
    #expect(!rebasing.canStart(branch: "main", authorName: "A", authorEmail: "a@b.c"))
    #expect(rebasing.canContinue(authorName: "A", authorEmail: "a@b.c"))
    #expect(!rebasing.canContinue(authorName: "A", authorEmail: ""))
}

@MainActor @Test func anAnnotatedTagNeedsAnAuthor() {
    let model = LocalGitHistoryModel(root: URL(fileURLWithPath: "/"), git: git(answering: ""))
    #expect(model.canCreateTag(name: "v1", message: "", authorName: "", authorEmail: ""))
    #expect(!model.canCreateTag(name: " ", message: "", authorName: "", authorEmail: ""))
    #expect(!model.canCreateTag(name: "v1", message: "First", authorName: "", authorEmail: ""))
    #expect(model.canCreateTag(name: "v1", message: "First", authorName: "A", authorEmail: "a@b.c"))
}

@MainActor @Test func theCheckedOutBranchStays() async {
    let model = LocalGitBranchModel(
        root: URL(fileURLWithPath: "/"),
        git: git(answering: #"""
            {"ok":true,"value":{"branch":"main","clean":true,"entries":[],"branches":["main","b"],"repoState":"merge"}}
            """#))
    await model.refresh()
    #expect(model.status?.operationInProgress == .merge)
    #expect(!model.canSwitch(to: "main") && !model.canDelete("main"))
    #expect(model.canSwitch(to: "b") && model.canDelete("b"))
}

@Test func pullRequestStageDecidesItsActions() throws {
    func detail(draft: Bool, merged: Bool) throws -> GitHubPullRequestDetail {
        let json = """
            {"id":1,"number":2,"title":"T","state":"open","draft":\(draft),"merged":\(merged),
             "html_url":"https://example.com","head":{"ref":"a","sha":"1"},"base":{"ref":"b","sha":"2"},"node_id":"n"}
            """
        return try JSONDecoder().decode(GitHubPullRequestDetail.self, from: Data(json.utf8))
    }
    let open = try detail(draft: false, merged: false)
    #expect(open.stage == .other("open") && open.canConvertToDraft && !open.canMarkReady)
    let draft = try detail(draft: true, merged: false)
    #expect(draft.stage == .draft && draft.canMarkReady && !draft.canConvertToDraft)
    let merged = try detail(draft: false, merged: true)
    #expect(merged.stage == .merged && !merged.acceptsChanges && !merged.canConvertToDraft)
    #expect(try detail(draft: true, merged: true).stage == .draft)
}
#endif
