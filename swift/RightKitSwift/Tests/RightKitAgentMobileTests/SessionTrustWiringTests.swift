// The trust rules where they act: the real screen model, conversation and runtime over a scripted engine
// function table. Each test fails when the step it names is taken out.
#if os(iOS) || os(macOS)
import Foundation
import RightKitAgentClient
import RightKitCloudProviders
import RightKitCredentials
import RightKitFS
import RightKitGitHub
import RightKitLLM
import RightKitStore
import Testing
@testable import RightKitAgentMobile

private let trusted = LocalWorkspaceTrustStore.trusted
private let untrusted = LocalWorkspaceTrustStore.untrusted

private struct Turn: Equatable {
    let text: String
    let trust: String
    let stopped: Bool
}

/// The engine behind the C table. Like the real one it lowers its stop flag as a turn starts, and answers a
/// checkpoint only between turns.
private final class ScriptedEngine: @unchecked Sendable {
    private let lock = NSLock()
    private var openedTrusts: [String] = []
    private var finished: [Turn] = []
    private var stopped: Set<Int> = []
    private var running: Set<Int> = []
    private var checkpointsWaiting = 0
    private var holdsTurns = false
    private var holdsCheckpoints = false
    private var refusesToOpen = false

    var opened: [String] { lock.withLock { openedTrusts } }
    var turns: [Turn] { lock.withLock { finished } }
    var isRunningATurn: Bool { lock.withLock { !running.isEmpty } }
    var isCheckpointWaiting: Bool { lock.withLock { checkpointsWaiting > 0 } }

    func reset() {
        lock.withLock {
            openedTrusts = []
            finished = []
            stopped = []
            running = []
            holdsTurns = false
            holdsCheckpoints = false
            refusesToOpen = false
        }
    }

    func holdTurns(_ hold: Bool) { lock.withLock { holdsTurns = hold } }
    func holdCheckpoints(_ hold: Bool) { lock.withLock { holdsCheckpoints = hold } }
    func refuseToOpen() { lock.withLock { refusesToOpen = true } }

    private func block(until ready: () -> Bool) {
        let deadline = Date().addingTimeInterval(5)
        while !lock.withLock(ready), Date() < deadline { usleep(2_000) }
    }

    func open(_ configuration: UnsafePointer<CChar>?) -> OpaquePointer? {
        guard let configuration,
              let object = try? JSONSerialization.jsonObject(with: Data(String(cString: configuration).utf8)),
              let trust = (object as? [String: Any])?["workspaceTrust"] as? String else { return nil }
        return lock.withLock {
            guard !refusesToOpen else { return nil }
            openedTrusts.append(trust)
            return OpaquePointer(bitPattern: openedTrusts.count)
        }
    }

    func submit(_ handle: OpaquePointer?, _ text: UnsafePointer<CChar>?) -> Int32 {
        let id = Int(bitPattern: handle)
        let words = text.map { String(cString: $0) } ?? ""
        lock.withLock {
            stopped.remove(id)
            running.insert(id)
        }
        block { !holdsTurns || stopped.contains(id) }
        lock.withLock {
            finished.append(Turn(text: words, trust: openedTrusts[id - 1], stopped: stopped.contains(id)))
            running.remove(id)
        }
        return 0
    }

    func stop(_ handle: OpaquePointer?) {
        lock.withLock { _ = stopped.insert(Int(bitPattern: handle)) }
    }

    func checkpoint(_ handle: OpaquePointer?) -> UnsafeMutablePointer<CChar>? {
        let id = Int(bitPattern: handle)
        lock.withLock { checkpointsWaiting += 1 }
        block { !running.contains(id) && !holdsCheckpoints }
        lock.withLock { checkpointsWaiting -= 1 }
        return strdup("state")
    }
}

private let scripted = ScriptedEngine()

private func scriptedEngine() -> LocalAgentEngine {
    let unused: LocalAgentEngine.JSONCall = { _ in nil }
    return LocalAgentEngine(
        runtimeDeferInboxWork: { _, _ in 0 },
        runtimeResolveInboxWork: { _, _, _, _, _ in 0 },
        runtimePostLocalInboxMessage: { _, _, _, _ in 0 },
        runtimeReadAsyncInbox: { _, _ in nil },
        stringFree: { free($0) },
        runtimeAcknowledgeAsyncInbox: { _, _ in 0 },
        runtimeLastError: { _ in nil },
        installWasmExecutor: { _, _ in 0 },
        wasmExecute: { _ in nil },
        wasmResponseFree: { _ in },
        installWebRenderer: { _, _ in 0 },
        webRender: { _, _ in nil },
        webResponseFree: { _ in },
        runtimeNew: { configuration, _ in scripted.open(configuration) },
        runtimeFree: { _ in },
        runtimeSubmit: { handle, text in scripted.submit(handle, text) },
        runtimeTakeUndeliveredSteers: { _ in nil },
        runtimeDrainEvents: { _ in nil },
        runtimeCursor: { _ in 0 },
        runtimeSetCursor: { _, _ in },
        runtimeCheckpoint: { scripted.checkpoint($0) },
        runtimeSessionRecap: { _ in strdup("null") },
        runtimeSessionBriefing: { _ in strdup("null") },
        runtimeGoalCreate: { _, _ in nil },
        runtimeGoalStatus: { _ in strdup("null") },
        runtimeGoalAudit: { _ in nil },
        runtimeGoalStop: { _ in nil },
        runtimeDiffWalkthrough: { _, _ in nil },
        runtimeToolNames: { _ in nil },
        runtimeResolveApproval: { _, _, _ in 0 },
        runtimeResolveQuestion: { _, _, _ in 0 },
        runtimeResolvePlan: { _, _, _ in 0 },
        runtimePendingApprovals: { _ in nil },
        runtimeInterrupt: { scripted.stop($0) },
        runtimeSteer: { _, _ in 0 },
        runtimePendingCredentials: { _ in nil },
        runtimeResolveCredential: { _, _, _ in 0 },
        runtimeUpdateCloudflareCredential: { _, _ in 0 },
        conversationFork: unused,
        cloudProvisionWorkspace: unused,
        cloudStartRun: unused,
        cloudResumeEventsSince: unused,
        handoffBegin: unused,
        handoffConfirmQuiesced: unused,
        handoffIsInFlight: unused,
        handoffClear: unused,
        sessionPackageExport: unused,
        sessionPackageDecode: unused,
        handoffResumeAtDestination: unused,
        memoryList: unused,
        memoryDelete: unused,
        memoryWrite: unused,
        memorySetPinned: unused,
        auditLogRead: unused,
        skillsCatalogList: unused,
        skillsCatalogSearch: unused,
        pinnedContextPin: unused,
        pinnedContextUnpin: unused,
        pinnedContextList: unused,
        backgroundSyncRun: unused,
        backgroundSyncCancel: { _ in 0 },
        journalRepair: { _, _ in 0 },
        journalCursor: { _, _ in 0 },
        journalReplayRange: { _, _, _, _ in nil },
        teamFleetImport: unused,
        teamFleetDispatchAfterUserApproval: unused,
        teamFleetReceive: unused,
        teamFleetExecuteNext: unused)
}

private struct FolderDrafts: ComposerDraftPersisting {
    let directory: URL
    private func url(_ scope: ComposerDraftScope) -> URL { directory.appendingPathComponent(scope.sessionID) }
    func load(scope: ComposerDraftScope) -> String? { try? String(contentsOf: url(scope), encoding: .utf8) }
    func save(_ text: String, scope: ComposerDraftScope) {
        try? text.write(to: url(scope), atomically: true, encoding: .utf8)
    }
    func remove(scope: ComposerDraftScope) { try? FileManager.default.removeItem(at: url(scope)) }
}

private struct NoCloudflareSignIn: CloudflareOAuthClientProtocol {
    func authorize() async throws -> CloudflareOAuthCredential { throw CancellationError() }
    func refresh(_ credential: CloudflareOAuthCredential) async throws -> CloudflareOAuthCredential { credential }
    func revoke(_ credential: CloudflareOAuthCredential) async {}
}

private let labels = AgentSessionScreenLabels(
    removedAccountID: "removed", generalWorkspaceName: "general", generalChatSource: "app://general-chat",
    generalChatTitle: "chat", runtimeDirectory: ".runtime", attachmentsDirectory: "attachments",
    attachmentsHeading: "", tooManyAttachments: "", speakRepliesKeyPrefix: "speak.", removedProvider: "",
    chatStillRunning: "", accountMissing: "", workspaceMissing: "", trustUndecided: "",
    generalChatUnavailable: "", noCheckpoint: "", forkNotResumable: "", retrySuffix: "", editedSuffix: "",
    pairBeforeSessionLink: "", runtimeShutDown: "", missingText: "", attachFailed: { $0 }, exportFailed: { $0 },
    noModelsEnabled: { $0 }, noProject: { $0 }, noGitHubRemote: { $0 }, unreadableProject: { name, _ in name },
    sessionNotFound: { $0 }, noTemplate: { $0 })

/// An open chat in a project, on screen, as after its first message.
@MainActor
private struct Screen {
    let session: AgentSessionScreenModel
    let host: AgentSessionScreenHost
    let project: LocalWorkspace
    let decisions: LocalWorkspaceTrustStore
    let account: ProviderAccount

    init(trust: String) async throws {
        scripted.reset()
        let folder = FileManager.default.temporaryDirectory
            .appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let suite = "rightkit.tests.trustwiring.\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        let engine = scriptedEngine()
        let model = AgentConversationModel(host: AgentConversationHost(
            labels: AgentConversationLabels(
                initialModelName: "m", untitledChat: "", requestNoLongerWaiting: "", credentialRejected: "",
                applyingResults: "", noSessionToPin: "", working: { _ in "" }),
            runtimeBridge: LocalRuntimeBridge(engine: engine),
            signal: { _ in }, keepScreenAwake: { _ in }, isAppActive: { true }, notify: { _, _, _ in }))
        let providers = ProviderAccountStore(
            defaultsKey: "accounts", unlockReason: { _ in "" }, defaults: defaults,
            secrets: SecretStore(service: suite))
        let account = ProviderAccount(
            label: "Provider", wireProtocol: .openai, baseURL: "https://example.invalid", model: "m")
        try providers.save(account, apiKey: "key")
        let workspaces = LocalWorkspaceStore(
            defaultsKey: "workspaces", unavailableRoot: folder, resolveRoot: { folder }, defaults: defaults)
        let project = try #require(workspaces.create(named: "p"))
        let sessions = AgentSessionStore<TranscriptMessage, UsageState>(
            labels: .init(
                untitled: "", newerVersion: "", unreadable: { $0 }, backupFailed: { $0 }, saveFailed: { $0 }),
            fileURL: folder.appendingPathComponent("sessions.json"))
        let decisions = LocalWorkspaceTrustStore(defaults: defaults)
        decisions.record(trust, for: project.id)
        let drafts = ComposerDraftStore(persistence: FolderDrafts(directory: folder))
        let lockGate = AppLockGate(requireBiometricsKey: "lock", defaults: defaults)
        let draftScope: (String) -> ComposerDraftScope = { ComposerDraftScope(daemonID: "d", sessionID: $0) }
        let settings = AgentSessionEngineSettings(
            engine: engine, bundledSkillsDir: nil, budgetCeilingKey: "ceiling",
            removedAccountID: "removed", removedModelID: "removed", removedMessage: "")
        let host = AgentSessionScreenHost(
            providers: providers,
            routing: RoleModelRoutingStore<String>(defaultsKey: "routing", defaults: defaults),
            webSearch: WebSearchCredentialStore(unlockReason: "", secrets: SecretStore(service: suite)),
            workspaces: workspaces,
            sessions: sessions,
            lockGate: lockGate,
            github: GitHubAccountStore(
                defaultsPrefix: "github.", secrets: SecretStore(service: suite), clientID: { "" },
                defaults: defaults),
            cloudflare: CloudflareAccountStore(
                defaultsPrefix: "cloudflare.", secrets: SecretStore(service: suite),
                oauthClient: NoCloudflareSignIn(), defaults: defaults),
            workspaceTrust: decisions,
            drafts: drafts,
            draftScope: draftScope,
            continuedProcessing: nil,
            runtimeBridge: LocalRuntimeBridge(engine: engine),
            makeGit: { fatalError("no Git in these tests") },
            makeConnectors: {
                LocalMCPConnectorStore(
                    configsKey: "connectors", secrets: MCPSecretStore(service: suite),
                    sessionSecrets: SessionSecretsStore(service: suite, defaults: defaults),
                    messages: MCPConnectorMessages(
                        fieldsRequired: "", endpointNotAllowed: "", nameTaken: "",
                        secretUnavailable: { $0 }, unlockReason: ""),
                    defaults: defaults)
            },
            launch: { request in
                await model.start(
                    request, settings: settings, sessions: sessions, drafts: drafts,
                    draftScope: draftScope, cloudflare: nil, lockGate: lockGate)
            },
            stopVoice: {})
        let session = AgentSessionScreenModel(model: model, labels: labels)
        session.selectedAccountId = account.id
        session.selectedModelId = "m"
        session.selectedWorkspaceId = project.id
        session.homeVisible = false
        await session.start(host: host)
        try #require(model.state == .ready)
        self.session = session
        self.host = host
        self.project = project
        self.decisions = decisions
        self.account = account
    }

    func decide(_ trust: String) async {
        decisions.record(trust, for: project.id)
        await session.trustChanged(for: project.id, host: host)
    }

    func close() { host.providers.remove(account) }
}

@MainActor
private func until(_ condition: () -> Bool) async {
    for _ in 0..<1_000 where !condition() { try? await Task.sleep(for: .milliseconds(5)) }
    #expect(condition())
}

@Suite(.serialized)
@MainActor
struct SessionTrustWiringTests {
    /// Fails without the relaunch in `trustChanged`, or without the halt before `shutDown`'s checkpoint.
    @Test func aRevokeStopsTheRunningTurnAndReopensUntrusted() async throws {
        let screen = try await Screen(trust: trusted)
        defer { screen.close() }
        scripted.holdTurns(true)
        let send = Task { await screen.session.model.send("go") }
        await until { scripted.isRunningATurn }

        await screen.decide(untrusted)
        scripted.holdTurns(false)
        await send.value

        #expect(scripted.turns == [Turn(text: "go", trust: trusted, stopped: true)])
        #expect(scripted.opened == [trusted, untrusted])
        #expect(screen.session.model.state == .ready)
    }

    /// Fails when `trustChanged` does not hand the grant to the conversation, or a turn does not take it up.
    @Test func aGrantDuringARunningTurnAppliesFromTheNextTurn() async throws {
        let screen = try await Screen(trust: untrusted)
        defer { screen.close() }
        scripted.holdTurns(true)
        let send = Task { await screen.session.model.send("one") }
        await until { scripted.isRunningATurn }
        await screen.session.model.send("two")

        await screen.decide(trusted)
        #expect(scripted.opened == [untrusted])
        #expect(screen.session.model.state == .running)
        scripted.holdTurns(false)
        await send.value

        #expect(scripted.turns == [
            Turn(text: "one", trust: untrusted, stopped: false),
            Turn(text: "two", trust: trusted, stopped: false),
        ])
    }

    @Test func aGrantJustAfterSendKeepsTheMessage() async throws {
        let screen = try await Screen(trust: untrusted)
        defer { screen.close() }
        screen.session.composer = "q"
        screen.session.sendComposer(attachments: [], host: screen.host, accepted: {})

        await screen.decide(trusted)
        await until { !scripted.turns.isEmpty }

        #expect(scripted.turns == [Turn(text: "q", trust: trusted, stopped: false)])
    }

    @Test func aGrantWhileATurnIsBeingPreparedAppliesFromTheTurnAfter() async throws {
        let screen = try await Screen(trust: untrusted)
        defer { screen.close() }
        scripted.holdCheckpoints(true)
        let send = Task { await screen.session.model.send("one") }
        await until { scripted.isCheckpointWaiting }
        #expect(screen.session.model.state == .ready)

        await screen.decide(trusted)
        scripted.holdCheckpoints(false)
        await send.value
        await screen.session.model.send("two")

        #expect(scripted.turns == [
            Turn(text: "one", trust: untrusted, stopped: false),
            Turn(text: "two", trust: trusted, stopped: false),
        ])
    }

    @Test func aGrantTakenBackBeforeTheNextTurnNeverOpensTrusted() async throws {
        let screen = try await Screen(trust: untrusted)
        defer { screen.close() }
        await screen.decide(trusted)
        await screen.decide(untrusted)
        await screen.session.model.send("one")

        #expect(scripted.opened == [untrusted])
    }

    /// The chat launched untrusted and its engine took the grant up later: the revoke must still see it.
    @Test func aRevokeAfterAGrantWasTakenUpReopensUntrusted() async throws {
        let screen = try await Screen(trust: untrusted)
        defer { screen.close() }
        await screen.decide(trusted)
        await screen.session.model.send("one")
        await screen.decide(untrusted)
        await screen.session.model.send("two")

        #expect(scripted.opened == [untrusted, trusted, untrusted])
        #expect(scripted.turns.map(\.trust) == [trusted, untrusted])
    }

    @Test func aReopenThatFailsGivesTheWordsBack() async throws {
        let screen = try await Screen(trust: untrusted)
        defer { screen.close() }
        await screen.decide(trusted)
        scripted.refuseToOpen()
        await screen.session.model.send("one")

        #expect(scripted.turns.isEmpty)
        #expect(screen.session.model.composerReturns.map(\.text) == ["one"])
    }
}
#endif
