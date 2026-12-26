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
    private var holdsOpening = false
    private var stopsToLose = 0
    private var failsCheckpoints = false
    private var opening = false

    var isOpening: Bool { lock.withLock { opening } }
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
            holdsOpening = false
            opening = false
            stopsToLose = 0
            failsCheckpoints = false
        }
    }

    func holdTurns(_ hold: Bool) { lock.withLock { holdsTurns = hold } }
    func holdCheckpoints(_ hold: Bool) { lock.withLock { holdsCheckpoints = hold } }
    func refuseToOpen(_ refuse: Bool) { lock.withLock { refusesToOpen = refuse } }
    func holdOpening(_ hold: Bool) { lock.withLock { holdsOpening = hold } }
    /// The stop the real engine loses when it arrives before the turn has lowered the flag.
    func loseNextStop() { lock.withLock { stopsToLose = 1 } }
    func failCheckpoints(_ fail: Bool) { lock.withLock { failsCheckpoints = fail } }

    /// The last step of opening an engine: its tool names are asked for.
    func toolNames() -> UnsafeMutablePointer<CChar>? {
        lock.withLock { opening = holdsOpening }
        block { !holdsOpening }
        lock.withLock { opening = false }
        return nil
    }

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
        lock.withLock {
            if stopsToLose > 0 { stopsToLose -= 1 } else { stopped.insert(Int(bitPattern: handle)) }
        }
    }

    func checkpoint(_ handle: OpaquePointer?) -> UnsafeMutablePointer<CChar>? {
        let id = Int(bitPattern: handle)
        lock.withLock { checkpointsWaiting += 1 }
        block { !running.contains(id) && !holdsCheckpoints }
        lock.withLock { checkpointsWaiting -= 1 }
        return lock.withLock { failsCheckpoints } ? nil : strdup("state")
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
        runtimeToolNames: { _ in scripted.toolNames() },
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

/// A host that waits between being handed a launch and opening it.
@MainActor
private final class HostWait {
    var holds = false
    private(set) var isWaiting = false

    func pass() async {
        isWaiting = holds
        while holds { try? await Task.sleep(for: .milliseconds(2)) }
    }
}

/// An open chat in a project, on screen, as after its first message.
@MainActor
private struct Screen {
    let session: AgentSessionScreenModel
    let host: AgentSessionScreenHost
    let project: LocalWorkspace
    let account: ProviderAccount
    let decisions: LocalWorkspaceTrustStore
    let wait: HostWait
    private let cleanup: [@MainActor () -> Void]

    init(trust: String) async throws {
        // An unsigned test process may not use the Keychain (-34018): the stores keep their secrets in memory.
        setenv("RIGHTKIT_NO_KEYCHAIN", "1", 1)
        scripted.reset()
        let folder = FileManager.default.temporaryDirectory
            .appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let suite = "rightkit.tests.trustwiring.\(UUID().uuidString)"
        // What this test made goes again, also when the set-up itself throws.
        var cleanup: [@MainActor () -> Void] = [
            { try? FileManager.default.removeItem(at: folder) },
            { UserDefaults.standard.removePersistentDomain(forName: suite) },
        ]
        var isSetUp = false
        defer { if !isSetUp { cleanup.reversed().forEach { $0() } } }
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
        cleanup.append { providers.remove(account) }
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
        // Nobody can answer a device prompt in a test: the owner has turned the lock off.
        defaults.set(false, forKey: "lock")
        let lockGate = AppLockGate(requireBiometricsKey: "lock", defaults: defaults)
        let draftScope: (String) -> ComposerDraftScope = { ComposerDraftScope(daemonID: "d", sessionID: $0) }
        let settings = AgentSessionEngineSettings(
            engine: engine, bundledSkillsDir: nil, budgetCeilingKey: "ceiling",
            removedAccountID: "removed", removedModelID: "removed", removedMessage: "")
        let wait = HostWait()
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
                await wait.pass()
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
        self.account = account
        self.decisions = decisions
        self.wait = wait
        self.cleanup = cleanup
        isSetUp = true
    }

    func decide(_ trust: String) async {
        decisions.record(trust, for: project.id)
        await session.trustChanged(for: project.id, host: host)
    }

    func close() { cleanup.reversed().forEach { $0() } }

    var draftOfOpenChat: String { session.model.currentSessionId.map { draft(of: $0) } ?? "" }

    func draft(of sessionID: String) -> String { host.drafts.load(scope: host.draftScope(sessionID)) }

    /// What the screen's observer does with returned words.
    func takeReturns() { session.restoreToComposer(session.model.takeComposerReturns(), host: host) }

    /// Sends "one" on a chat whose engine is reopening for a grant, and runs `close` before it has opened.
    func sendThenCloseMidReopen(_ close: @escaping @MainActor () async -> Void) async {
        await decide(trusted)
        scripted.holdOpening(true)
        let send = Task { await session.model.send("one") }
        await until { scripted.isOpening }
        let closing = Task { await close() }
        await until { session.model.state == .idle }
        scripted.holdOpening(false)
        await closing.value
        await send.value
        takeReturns()
    }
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
        #expect(screen.session.model.lastTurnStopped)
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
        scripted.refuseToOpen(true)
        await screen.session.model.send("one")
        screen.takeReturns()

        #expect(scripted.turns.isEmpty)
        #expect(screen.session.composer == "one")
    }

    @Test func aReopenThatFailsKeepsAQueuedMessageQueued() async throws {
        let screen = try await Screen(trust: untrusted)
        defer { screen.close() }
        scripted.holdTurns(true)
        let send = Task { await screen.session.model.send("one") }
        await until { scripted.isRunningATurn }
        await screen.session.model.send("two")
        await screen.decide(trusted)
        scripted.refuseToOpen(true)
        scripted.holdTurns(false)
        await send.value

        #expect(screen.session.model.queuedInstructions.map(\.text) == ["two"])
        #expect(screen.session.model.canResumeQueue)
        scripted.refuseToOpen(false)
        await screen.session.model.send("three")

        #expect(scripted.turns.map(\.text) == ["one", "two", "three"])
    }

    @Test func aMessageQueuedWhileAFailedTurnWasPreparedStaysAheadOfANewerOne() async throws {
        let screen = try await Screen(trust: untrusted)
        defer { screen.close() }
        await screen.decide(trusted)
        scripted.holdCheckpoints(true)
        let send = Task { await screen.session.model.send("one") }
        await until { scripted.isCheckpointWaiting }
        await screen.session.model.send("two")
        scripted.refuseToOpen(true)
        scripted.holdCheckpoints(false)
        await send.value
        screen.takeReturns()

        #expect(screen.session.composer == "one")
        #expect(screen.session.model.queuedInstructions.map(\.text) == ["two"])
        #expect(screen.session.model.canResumeQueue)
        scripted.refuseToOpen(false)
        await screen.session.model.send("one")
        #expect(scripted.turns.map(\.text) == ["two", "one"])
    }

    @Test func stopHoldsEvenWhenTheEngineLosesTheFirstOne() async throws {
        let screen = try await Screen(trust: trusted)
        defer { screen.close() }
        scripted.holdTurns(true)
        let send = Task { await screen.session.model.send("go") }
        await until { scripted.isRunningATurn }
        scripted.loseNextStop()

        await screen.session.model.interrupt()
        await send.value

        #expect(scripted.turns == [Turn(text: "go", trust: trusted, stopped: true)])
    }

    @Test func suspendHoldsEvenWhenTheEngineLosesTheFirstStop() async throws {
        let screen = try await Screen(trust: trusted)
        defer { screen.close() }
        scripted.holdTurns(true)
        let send = Task { await screen.session.model.send("go") }
        await until { scripted.isRunningATurn }
        scripted.loseNextStop()

        await screen.session.model.suspend()
        await send.value

        #expect(scripted.turns == [Turn(text: "go", trust: trusted, stopped: true)])
    }

    @Test func aSuspendWhileTheEngineReopensHoldsTheMessage() async throws {
        let screen = try await Screen(trust: untrusted)
        defer { screen.close() }
        await screen.decide(trusted)
        scripted.holdOpening(true)
        let send = Task { await screen.session.model.send("one") }
        await until { scripted.isOpening }
        let suspending = Task { await screen.session.model.suspend() }
        await until { screen.session.model.suspensions == 1 }
        scripted.holdOpening(false)
        await suspending.value
        await send.value
        screen.takeReturns()

        #expect(scripted.turns.isEmpty)
        #expect(screen.session.composer == "one")
    }

    @Test func aSuspendJustBeforeTheTurnStartsHoldsTheMessage() async throws {
        let screen = try await Screen(trust: trusted)
        defer { screen.close() }
        scripted.holdCheckpoints(true)
        let send = Task { await screen.session.model.send("one") }
        await until { scripted.isCheckpointWaiting }
        let suspending = Task { await screen.session.model.suspend() }
        await until { screen.session.model.suspensions == 1 }
        scripted.holdCheckpoints(false)
        await suspending.value
        await send.value
        screen.takeReturns()

        #expect(scripted.turns.isEmpty)
        #expect(screen.session.model.messages.isEmpty)
        #expect(screen.session.composer == "one")
    }

    /// The other chat opens while the first chat's checkpoint is still being answered.
    @Test func aCheckpointAnsweredLateSavesItsOwnChatsMessages() async throws {
        let screen = try await Screen(trust: trusted)
        defer { screen.close() }
        await screen.session.model.send("one")
        let first = try #require(screen.session.model.currentSessionId)
        let sessions = screen.host.sessions
        let other = sessions.create(workspaceId: screen.project.id, providerAccountId: screen.account.id, model: "m")
        sessions.checkpoint(
            id: other.id, checkpointJson: nil, messages: [TranscriptMessage(id: "b", role: .user, text: "other")])
        let saved = try #require(sessions.record(id: other.id))
        scripted.holdCheckpoints(true)
        let save = Task { await screen.session.model.checkpointNow() }
        await until { scripted.isCheckpointWaiting }

        screen.session.model.showSavedHistory(saved)
        scripted.holdCheckpoints(false)
        await save.value

        #expect(sessions.record(id: first)?.messages.map(\.text) == ["one"])
    }

    @Test func aGrantIsNotTakenUpWithoutACheckpointToReopenFrom() async throws {
        let screen = try await Screen(trust: untrusted)
        defer { screen.close() }
        await screen.session.model.send("one")
        let id = try #require(screen.session.model.currentSessionId)
        await screen.decide(trusted)
        scripted.failCheckpoints(true)
        await screen.session.model.send("two")

        #expect(screen.host.sessions.record(id: id)?.checkpointJson == "state")
        #expect(screen.host.sessions.record(id: id)?.messages.map(\.text) == ["one", "two"])
        scripted.failCheckpoints(false)
        await screen.session.model.send("three")
        #expect(scripted.turns.map(\.trust) == [untrusted, untrusted, trusted])
    }

    @Test func anIdleEngineThatCannotBeCheckpointedIsKept() async throws {
        let screen = try await Screen(trust: trusted)
        defer { screen.close() }
        screen.session.model.isSessionOnScreen = false
        scripted.failCheckpoints(true)

        await screen.session.model.stopIdleEngine()

        #expect(screen.session.model.engineState == .running)
    }

    @Test func aRevokeOfAnIdleStoppedEngineReopensUntrusted() async throws {
        let screen = try await Screen(trust: trusted)
        defer { screen.close() }
        screen.session.model.isSessionOnScreen = false
        await screen.session.model.stopIdleEngine()
        #expect(screen.session.model.engineState == .stoppedIdle)

        await screen.decide(untrusted)
        await screen.session.model.send("one")

        #expect(scripted.opened == [trusted, untrusted])
        #expect(scripted.turns.map(\.trust) == [untrusted])
    }

    @Test func aLaunchThatFailsPutsTheWordsBack() async throws {
        let screen = try await Screen(trust: trusted)
        defer { screen.close() }
        screen.session.composer = "words"
        let message = try #require(screen.session.beginLauncherMessage())
        scripted.refuseToOpen(true)

        await screen.session.finishLauncherMessage(message, host: screen.host, attachments: { [] }, accepted: {})

        let id = try #require(screen.session.model.currentSessionId)
        #expect(screen.draft(of: id) == "words")
        // What the screen does when the open chat changes.
        screen.session.loadDraft(sessionID: id, host: screen.host)
        #expect(screen.session.composer == "words")
    }

    @Test func wordsTypedWhileALaunchFailsFollowTheOldOnes() async throws {
        let screen = try await Screen(trust: trusted)
        defer { screen.close() }
        screen.session.composer = "words"
        let message = try #require(screen.session.beginLauncherMessage())
        scripted.refuseToOpen(true)
        screen.wait.holds = true
        let start = Task {
            await screen.session.finishLauncherMessage(message, host: screen.host, attachments: { [] }, accepted: {})
        }
        await until { screen.wait.isWaiting }
        screen.session.composer = "newer"
        screen.wait.holds = false
        await start.value

        #expect(screen.session.composer == "words\nnewer")
        #expect(screen.draftOfOpenChat == "words\nnewer")
    }

    @Test func wordsTypedWhileALaunchOpensStayInTheComposer() async throws {
        let screen = try await Screen(trust: trusted)
        defer { screen.close() }
        screen.session.composer = "words"
        let message = try #require(screen.session.beginLauncherMessage())
        screen.wait.holds = true
        let start = Task {
            await screen.session.finishLauncherMessage(message, host: screen.host, attachments: { [] }, accepted: {})
        }
        await until { screen.wait.isWaiting }
        screen.session.composer = "newer"
        screen.wait.holds = false
        await start.value

        #expect(screen.session.composer == "newer")
        #expect(scripted.turns.map(\.text) == ["words"])
    }

    /// No chat was made, so the launcher is still showing the composer.
    @Test func wordsTypedOverALaunchThatMakesNoChatFollowTheOldOnes() async throws {
        let screen = try await Screen(trust: trusted)
        defer { screen.close() }
        screen.session.composer = "words"
        let message = try #require(screen.session.beginLauncherMessage())
        screen.session.composer = "newer"
        screen.session.selectedAccountId = "gone"

        await screen.session.finishLauncherMessage(message, host: screen.host, attachments: { [] }, accepted: {})

        #expect(screen.session.composer == "words\nnewer")
        #expect(screen.session.homeDraft == "words\nnewer")
    }

    @Test func aReopenThatFailsDoesNotPauseAnEmptyQueue() async throws {
        let screen = try await Screen(trust: untrusted)
        defer { screen.close() }
        await screen.decide(trusted)
        scripted.refuseToOpen(true)

        await screen.session.model.send("one")

        #expect(!screen.session.model.queuePaused)
    }

    /// The project sheet records the decision, then tells the model which project changed.
    @Test func aDecisionAboutAnotherProjectLeavesTheOpenChat() async throws {
        let screen = try await Screen(trust: trusted)
        defer { screen.close() }
        screen.decisions.record(untrusted, for: "another")

        await screen.session.trustChanged(for: "another", host: screen.host)

        #expect(scripted.opened == [trusted])
        #expect(screen.session.model.state == .ready)
    }

    @Test func aRevokeFromTheProjectSheetOnTheLauncherClosesTheChat() async throws {
        let screen = try await Screen(trust: trusted)
        defer { screen.close() }
        let id = try #require(screen.session.model.currentSessionId)
        screen.session.returnHome(host: screen.host)

        await screen.decide(untrusted)

        #expect(screen.session.model.currentSessionId == nil)
        #expect(scripted.opened == [trusted])
        let record = try #require(screen.host.sessions.record(id: id))
        await screen.session.resume(record, host: screen.host)
        #expect(scripted.opened == [trusted, untrusted])
    }

    @Test func aRevokeDuringTheReopenGivesTheMessageBack() async throws {
        let screen = try await Screen(trust: untrusted)
        defer { screen.close() }

        await screen.sendThenCloseMidReopen { await screen.decide(untrusted) }

        #expect(scripted.turns.isEmpty)
        #expect(scripted.opened == [untrusted, trusted, untrusted])
        #expect(screen.session.composer == "one")
        #expect(screen.draftOfOpenChat == "one")
    }

    @Test func switchingChatsDuringTheReopenLeavesTheMessageInItsOwnDraft() async throws {
        let screen = try await Screen(trust: untrusted)
        defer { screen.close() }
        let first = try #require(screen.session.model.currentSessionId)
        let other = screen.host.sessions.create(
            workspaceId: screen.project.id, providerAccountId: screen.account.id, model: "m")

        await screen.sendThenCloseMidReopen { await screen.session.resume(other, host: screen.host) }

        #expect(scripted.turns.isEmpty)
        #expect(screen.draft(of: first) == "one")
        #expect(screen.session.composer.isEmpty)
    }

    @Test func deletingTheChatDuringTheReopenKeepsTheMessageForUndo() async throws {
        let screen = try await Screen(trust: untrusted)
        defer { screen.close() }
        let id = try #require(screen.session.model.currentSessionId)
        let record = try #require(screen.host.sessions.record(id: id))

        await screen.sendThenCloseMidReopen {
            _ = await screen.session.deleteChat(record, host: screen.host, returnHome: {})
        }

        #expect(scripted.turns.isEmpty)
        #expect(screen.draft(of: id) == "one")
    }

    /// A chat closed before the send has even started.
    @Test func aMessageSentToAClosedChatComesBackToIt() async throws {
        let screen = try await Screen(trust: trusted)
        defer { screen.close() }
        let id = try #require(screen.session.model.currentSessionId)
        await screen.session.model.shutDown()

        await screen.session.model.send("one")
        screen.takeReturns()

        #expect(screen.draft(of: id) == "one")
    }

    /// The new chat is not open yet, so the decision reaches nothing but the launch waiting in the host.
    @Test func aRevokeWhileTheHostWaitsOpensUntrusted() async throws {
        let screen = try await Screen(trust: trusted)
        defer { screen.close() }
        screen.wait.holds = true
        let start = Task { await screen.session.start(host: screen.host) }
        await until { screen.wait.isWaiting }

        await screen.decide(untrusted)
        screen.wait.holds = false
        await start.value

        #expect(scripted.opened == [trusted, untrusted])
    }
}
#endif
