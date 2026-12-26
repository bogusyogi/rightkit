#if !os(watchOS)
import Foundation
import Observation
import RightKitAgentClient

public struct LocalComposerReturn: Equatable {
    public let id: UUID
    public let origin: AgentInstructionOrigin<TranscriptMessage, UsageState>?
    public let text: String

    public nonisolated static func == (lhs: LocalComposerReturn, rhs: LocalComposerReturn) -> Bool { lhs.id == rhs.id }
}

@MainActor
final class LocalSteerLedger {
    private var items: [QueuedInstruction] = []

    func add(_ item: QueuedInstruction) { items.append(item) }

    func remove(_ id: UUID) { items.removeAll { $0.id == id } }

    func claim(_ text: String) -> QueuedInstruction? {
        let stem = text.replacingOccurrences(of: "... [truncated]", with: "")
        let index = items.firstIndex { $0.text == text }
            ?? items.firstIndex { $0.text.hasPrefix(stem) || $0.text.hasSuffix(text) }
            ?? items.indices.first
        return index.map { items.remove(at: $0) }
    }
}

@MainActor
@Observable
public final class AgentConversationModel {
    public enum State: Equatable {
        case idle
        case starting
        case ready
        case running
        case failed(String)
    }

    public private(set) var state: State = .idle {
        didSet {
            applyIdleTimerState()
            if oldValue == .running, state == .ready { host.signal(.turnCompleted) }
            if case .failed = state { host.signal(.sessionFailed) }
            if oldValue == .running, state != .running { engine.endTurn() }
        }
    }

    public enum EngineState: Equatable, Sendable {
        case running
        case stoppedIdle
    }
    public var engineState: EngineState { engine.isRunning ? .running : .stoppedIdle }

    public var pendingCards: [LocalPendingCard] { interactions.cards }
    public var pendingCard: LocalPendingCard? { interactions.card }
    public func selectPendingCard(_ id: String) { interactions.selectedCardId = id }
    public var pendingCredentials: [CredentialRequestState] { interactions.credentials }
    public var messages: [TranscriptMessage] { feed.messages }
    public var toolNames: [String] { engine.toolNames }
    public private(set) var currentSessionId: String?
    public private(set) var pinnedMessageIds: Set<String> = []
    public var queuedCount: Int { queue.count }
    public var sessionRecap: String? { recap.text }
    public var sessionBriefing: LocalSessionBriefing? { recap.briefing }
    public var goalStatus: LocalGoalStatus? { goal.status }
    public var goalError: String? { goal.error }
    public var isGoalAuditInFlight: Bool { goal.isAuditInFlight }

    public var isTurnActive: Bool { state == .running }

    public var queuedInstructions: [QueuedInstruction] { queue.items }
    public var queuePaused: Bool { queue.isPaused }
    /// Queued messages can be started by hand only between turns.
    public var canResumeQueue: Bool { !isTurnActive && !queuedInstructions.isEmpty }
    public var showsTurnControls: Bool { isTurnActive || !queuedInstructions.isEmpty }
    public var showsGoal: Bool { goalStatus != nil || goalError != nil }
    public var lastTurnStopped: Bool { feed.lastTurnStopped }

    public var isSessionOnScreen = true {
        didSet { syncForegroundLease() }
    }

    public private(set) var keepAwakeEnabled = true {
        didSet { applyIdleTimerState() }
    }

    private var runtime: LocalRuntime? { engine.runtime }
    public var currentRuntime: LocalRuntime? { engine.runtime }
    private var generation = 0
    /// A granted trust the open engine does not have yet: the next turn reopens the engine with it.
    @ObservationIgnored var nextTurnTrust: String?
    var engineTrust: String? { engine.workspaceTrust }
    /// The generation of the turn being prepared; one left over from a closed chat no longer counts.
    private var sendingGeneration: Int?
    private var isSending: Bool { sendingGeneration == generation }
    /// How often the app asked the turn to be suspended; a turn still being prepared then does not start.
    private(set) var suspensions = 0
    /// Set when a turn could not start: what was already queued is sent before anything newer.
    private var queueGoesFirst = false
    /// A direct message that is not yet in a transcript, with the chat it was sent in.
    private var unsent: (text: String, origin: AgentInstructionOrigin<TranscriptMessage, UsageState>)?
    private var holdSteers = false
    private var stopCount = 0
    public private(set) var composerReturns: [LocalComposerReturn] = []
    private var ledger = LocalSteerLedger()
    private let engine = LocalEngineHost()
    private let goal = LocalSessionGoal()
    private let queue = AgentInstructionQueue<TranscriptMessage, UsageState>()
    private let interactions: LocalPendingInteractions
    private let persistence: LocalSessionPersistence
    private let feed: LocalTranscriptFeed
    private let cloudflare = AgentCloudflareCredential()
    private let recap = LocalSessionRecap()
    private weak var continuedProcessing: (any AgentContinuedProcessing)?
    private var activeModelName: String
    private let host: AgentConversationHost

    public init(host: AgentConversationHost) {
        let pending = LocalPendingInteractions()
        let store = LocalSessionPersistence(host: host)
        self.host = host
        activeModelName = host.labels.initialModelName
        interactions = pending
        persistence = store
        feed = LocalTranscriptFeed(interactions: pending, persistence: store, signal: host.signal)
    }

    deinit {
        let engine = engine
        Task { @MainActor in engine.stopWatching() }
    }
}

extension AgentConversationModel {
    private func resetForStart(_ request: AgentConversationStart) {
        handBackUnsent()
        queueGoesFirst = false
        activeModelName = request.model
        nextTurnTrust = nil
        feed.clearTurnFlags()
        state = .starting
        feed.load(request.record.messages)
        queue.reset(store: request.store, sessionId: request.record.id, draft: request.draft)
        persistence.bind(store: request.store, sessionId: request.record.id, providerLabel: request.providerLabel)
        currentSessionId = request.record.id
        recap.reset()
        goal.reset()
        cloudflare.reset(request)
    }

    public func start(_ request: AgentConversationStart) async {
        if let refusal = request.refusal {
            state = .failed(refusal)
            return
        }
        resetForStart(request)
        generation += 1
        let startedGeneration = generation

        do {
            let runtime = try await request.launch(engine)
            // Closed or replaced while it opened: this engine must not serve a turn.
            guard generation == startedGeneration else { return await runtime.shutDown() }
            try await goal.load(from: runtime)
            guard generation == startedGeneration else { return await runtime.shutDown() }
            state = .ready
            engine.markRunning()
            syncForegroundLease()
            armIdleWatcher()
            host.signal(.sessionStarted)
            await checkpointNow()
        } catch {
            guard generation == startedGeneration else { return }
            state = .failed(Self.describe(error))
        }
    }

    public func send(
        _ text: String,
        continuedProcessing: (any AgentContinuedProcessing)? = nil
    ) async {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        if state == .running || isSending {
            enqueue(trimmed)
            return
        }
        if queueGoesFirst, state == .ready, !queue.isEmpty {
            enqueue(trimmed)
            await resumeQueue()
            return
        }
        await runMessage(trimmed, messageID: nil, continuedProcessing: continuedProcessing)
    }

    private func runMessage(
        _ trimmed: String,
        messageID: String?,
        continuedProcessing: (any AgentContinuedProcessing)?
    ) async {
        guard let turn = await prepareTurn(trimmed, messageID: messageID, continuedProcessing: continuedProcessing)
        else { return }
        let (runtime, startedGeneration) = turn

        guard let turnSucceeded = await runTurn(
            trimmed, on: runtime, generation: startedGeneration, continuedProcessing: continuedProcessing
        ) else { return }
        await finishTurn(succeeded: turnSucceeded, generation: startedGeneration)
    }

    private func prepareTurn(
        _ text: String,
        messageID: String?,
        continuedProcessing: (any AgentContinuedProcessing)?
    ) async -> (LocalRuntime, Int)? {
        let startedGeneration = generation
        let suspended = suspensions
        sendingGeneration = startedGeneration
        defer { if sendingGeneration == startedGeneration { sendingGeneration = nil } }
        // Held until it is in the transcript: a chat that closes first, or an engine that cannot open, gives
        // it back.
        if messageID == nil, let origin = persistence.origin { unsent = (text, origin) }
        await takeNextTurnTrust()
        if generation == startedGeneration, state == .ready, runtime == nil { _ = await restartEngine() }
        // Closed meanwhile: whatever closed it has already taken the message back.
        guard generation == startedGeneration else { return nil }
        guard let runtime, state == .ready, suspensions == suspended else {
            holdUnstarted(messageID)
            return nil
        }
        host.signal(.messageSent)

        attachContinuedProcessing(continuedProcessing)

        await cloudflare.refreshIfNeeded(runtime)
        guard generation == startedGeneration else { return nil }
        guard suspensions == suspended else {
            holdUnstarted(messageID)
            return nil
        }

        feed.clearTurnFlags()
        feed.append(role: .user, text: text, id: messages.contains(where: { $0.id == messageID }) ? nil : messageID)
        if messageID == nil { unsent = nil }
        let row = messages.last?.id
        await checkpointNow()
        guard generation == startedGeneration else { return nil }
        guard suspensions == suspended else {
            // Suspended before the turn started: the message leaves the transcript and is held.
            feed.load(messages.filter { $0.id != row })
            if messageID == nil, let origin = persistence.origin { unsent = (text, origin) }
            holdUnstarted(messageID)
            await checkpointNow()
            return nil
        }
        holdSteers = false
        ledger = LocalSteerLedger()
        state = .running
        engine.beginTurn()
        engine.startPolling { [weak self] in await self?.drain(runtime) }
        return (runtime, startedGeneration)
    }

    /// The turn could not start in this chat. A direct message goes back to the composer; a queued one stays
    /// queued. Either way the queue waits, visible, for the person to resume it.
    private func holdUnstarted(_ messageID: String?) {
        if messageID == nil {
            handBackUnsent()
        } else {
            queue.settleInFlight(succeeded: false)
        }
        // An empty queue is left running: what is queued from now on is sent as usual.
        guard !queue.isEmpty else { return }
        queue.pauseForInterrupt()
        queueGoesFirst = true
    }

    /// The message that had not started, which the caller now keeps.
    func takeUnsent() -> String? {
        defer { unsent = nil }
        return unsent?.text
    }

    private func handBackUnsent() {
        guard let held = unsent else { return }
        unsent = nil
        returnToComposer([QueuedInstruction(text: held.text)], to: held.origin)
    }

    private func takeNextTurnTrust() async {
        guard nextTurnTrust != nil, state == .ready else { return }
        let old = runtime
        let checkpoint = await old?.checkpoint()
        // Read again: the grant can be taken back, or the chat closed, while the checkpoint waits.
        guard let trust = nextTurnTrust, runtime == nil || runtime === old else { return }
        // Without a checkpoint of this engine a new one would open behind the chat and save over it: the
        // grant waits for a later turn.
        guard old == nil || checkpoint != nil else { return }
        nextTurnTrust = nil
        engine.reopenNextTurn(trust: trust, checkpoint: checkpoint)
        await old?.shutDown()
    }

    private func attachContinuedProcessing(_ continuedProcessing: (any AgentContinuedProcessing)?) {
        guard let continuedProcessing else { return }
        self.continuedProcessing = continuedProcessing
        _ = continuedProcessing.begin(sessionID: currentSessionId ?? UUID().uuidString, model: activeModelName) { [weak self] in
            await self?.suspend()
        }
    }

    private func runTurn(
        _ text: String,
        on runtime: LocalRuntime,
        generation startedGeneration: Int,
        continuedProcessing: (any AgentContinuedProcessing)?
    ) async -> Bool? {
        let origin = persistence.origin
        let turnSteers = ledger
        do {
            let result = try await runtime.submit(text)
            if generation == startedGeneration { await drain(runtime) }
            keep(result.undelivered, of: turnSteers, from: origin, live: generation == startedGeneration)
            if let failure = result.failure {
                guard generation == startedGeneration else { return nil }
                throw LocalRuntime.Failure.turn(failure)
            }
            guard generation == startedGeneration else { return nil }
            await drain(runtime)
            await recap.refresh(from: runtime)
            continuedProcessing?.pulse(host.labels.applyingResults)
            return true
        } catch {
            guard generation == startedGeneration else { return nil }
            await drain(runtime)
            if feed.interruptionRequested, case LocalRuntime.Failure.turn(let reason) = error,
               reason.localizedCaseInsensitiveContains("interrupted") {
                feed.markStopped()
            } else if messages.last?.role != .error {
                append(role: .error, text: Self.describe(error))
            }
            return false
        }
    }

    private func keep(_ texts: [String], of turn: LocalSteerLedger, from origin: AgentInstructionOrigin<TranscriptMessage, UsageState>?, live: Bool) {
        guard !texts.isEmpty, let origin else { return }
        var ids: Set<UUID> = []
        for text in texts {
            if let item = turn.claim(text) {
                ids.insert(item.id)
            } else {
                let item = QueuedInstruction(text: text, stage: .engine)
                if origin.addSteer(item) { ids.insert(item.id) } else { returnToComposer([item]) }
            }
        }
        origin.set(.steer, for: ids)
        if live { queue.markLive(ids) }
    }

    private func returnToComposer(
        _ items: [QueuedInstruction], to chat: AgentInstructionOrigin<TranscriptMessage, UsageState>? = nil
    ) {
        let origin = chat ?? persistence.origin
        origin?.set(.returning, for: Set(items.map(\.id)))
        composerReturns += items.map { LocalComposerReturn(id: $0.id, origin: origin, text: $0.text) }
    }

    public func takeComposerReturns() -> [LocalComposerReturn] {
        let returns = composerReturns
        composerReturns = []
        return returns
    }

    private func finishTurn(succeeded turnSucceeded: Bool, generation startedGeneration: Int) async {
        guard generation == startedGeneration else { return }
        queue.settleInFlight(succeeded: turnSucceeded)
        await checkpointNow()
        guard generation == startedGeneration else { return }
        engine.stopPolling()
        interactions.syncCredentials([])
        let shouldAdvance = queue.concludeTurn(succeeded: turnSucceeded)
        if holdSteers { returnToComposer(queue.takeSteers()) }
        state = .ready
        if turnSucceeded, !feed.interruptionRequested {
            await persistence.notifyTurnCompleted(onScreen: isSessionOnScreen)
        }
        if generation == startedGeneration, queue.hasSteers || (shouldAdvance && !queue.isPaused && !queue.isEmpty) {
            await dispatchNextQueuedInstruction()
        } else if generation == startedGeneration {
            self.continuedProcessing?.complete(success: turnSucceeded)
        }
    }

    public func showSavedHistory(_ record: AgentSessionRecord<TranscriptMessage, UsageState>) {
        feed.load(record.messages)
        activeModelName = record.model
        currentSessionId = record.id
        state = .idle
    }
}

extension AgentConversationModel {
    /// Shows the last turn of the reopened chat as stopped.
    func markTurnStopped() { feed.markStopped() }

    public func shutDown() async {
        generation += 1
        nextTurnTrust = nil
        handBackUnsent()
        engine.stopPolling()
        // Stopped before the checkpoint, which waits for the turn: its tools must not run on.
        if state == .running { await runtime?.halt() }
        state = .idle
        await checkpointNow()
        await engine.shutDown()
        queue.clear()
        goal.clearInFlight()
        currentSessionId = nil
        interactions.clear()
        continuedProcessing?.complete(success: false)
    }

    public func resolveApproval(toolCallId: String, approved: Bool) async {
        guard let runtime else { return }
        await runtime.resolveApproval(toolCallId: toolCallId, approved: approved)
        await drain(runtime)
    }

    public func resolveCredential(toolCallId: String, action: CredentialRequestAction) async {
        guard let runtime else { return }
        let secret: SecretString?
        switch action {
        case .supply(let value): secret = value
        case .decline: secret = nil
        }
        switch await runtime.resolveCredential(toolCallId: toolCallId, value: secret?.expose()) {
        case 1:
            interactions.dismissCredential(id: toolCallId)
        case -1:
            interactions.failCredential(id: toolCallId, message: host.labels.credentialRejected)
        default:
            interactions.dismissCredential(id: toolCallId)
            append(role: .error, text: host.labels.requestNoLongerWaiting)
        }
        await drain(runtime)
    }

    public func answerQuestion(questionId: String, answers: [LocalAskUserAnswer]) async {
        await submitQuestionAnswer(questionId: questionId, payload: interactions.payload(for: answers), skipped: false)
    }

    public func answerQuestion(questionId: String, flatAnswers: [String]) async {
        await submitQuestionAnswer(questionId: questionId, payload: interactions.payload(flat: flatAnswers), skipped: false)
    }

    public func skipQuestion(questionId: String) async {
        await submitQuestionAnswer(questionId: questionId, payload: ["__declined": true], skipped: true)
    }

    public func resolvePlan(planId: String, approved: Bool) async {
        guard let runtime else { return }
        let resolved = await runtime.resolvePlan(planId: planId, approved: approved)
        interactions.dismissPlan(id: planId)
        if resolved {
            feed.resolveInteraction(toolCallId: planId, approved: approved)
        } else {
            append(role: .error, text: host.labels.requestNoLongerWaiting)
        }
        await drain(runtime)
    }

    private func submitQuestionAnswer(questionId: String, payload: [String: Any], skipped: Bool) async {
        guard let runtime else { return }
        guard let data = try? JSONSerialization.data(withJSONObject: payload, options: [.sortedKeys]),
              let json = String(data: data, encoding: .utf8) else { return }
        let result = await runtime.resolveQuestion(questionId: questionId, answersJSON: json)
        switch result {
        case 1:
            interactions.dismissQuestion(id: questionId)
            if skipped { feed.resolveInteraction(toolCallId: questionId, approved: false) }
        case -1:
            break
        default:
            interactions.dismissQuestion(id: questionId)
            append(role: .error, text: host.labels.requestNoLongerWaiting)
        }
        await drain(runtime)
    }

    public func interrupt() async {
        guard state == .running, let runtime else { return }
        holdSteers = true
        stopCount += 1
        returnToComposer(queue.takeSteers())
        queue.pauseForInterrupt()
        feed.requestInterruption()
        interactions.clear()
        await runtime.halt()
    }

    /// Starts a goal from what the person typed; blank text is ignored.
    public func createGoal(_ text: String) async {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, let runtime else { return }
        await goal.create(trimmed, on: runtime) { await checkpointNow() }
    }

    public func auditGoal() async {
        guard let runtime, !goal.isAuditInFlight else { return }
        let auditGeneration = generation
        await goal.audit(
            on: runtime,
            isCurrent: { generation == auditGeneration },
            afterSuccess: { await checkpointNow() }
        )
    }

    public func stopGoal() async {
        guard let runtime else { return }
        await goal.stop(on: runtime) { await checkpointNow() }
    }

    public func enqueue(_ text: String) { queue.enqueue(text) }

    public func steer(_ text: String) async {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        let item = QueuedInstruction(text: trimmed, stage: .engine)
        guard let origin = persistence.origin, origin.addSteer(item) else {
            returnToComposer([item])
            return
        }
        let startedGeneration = generation
        let stops = stopCount
        if state == .running, let runtime {
            let turn = ledger
            turn.add(item)
            if await runtime.steer(trimmed) { return }
            turn.remove(item.id)
        }
        if generation != startedGeneration {
            origin.set(.steer, for: [item.id])
        } else if stops != stopCount || (holdSteers && state == .running) {
            returnToComposer([item])
        } else if state == .running || isSending || queue.hasSteers {
            hold(item, at: origin)
        } else if state == .ready, runtime != nil {
            hold(item, at: origin)
            await dispatchNextQueuedInstruction()
        } else {
            returnToComposer([item])
        }
    }

    private func hold(_ item: QueuedInstruction, at origin: AgentInstructionOrigin<TranscriptMessage, UsageState>) {
        origin.set(.steer, for: [item.id])
        queue.markLive([item.id])
    }

    public func updateQueuedInstruction(id: UUID, text: String) { queue.update(id: id, text: text) }

    public func removeQueuedInstruction(id: UUID) { queue.remove(id: id) }

    public func resumeQueue() async {
        guard state == .ready, !queue.isEmpty else { return }
        queueGoesFirst = false
        queue.resume()
        await dispatchNextQueuedInstruction()
    }

    private func dispatchNextQueuedInstruction() async {
        guard state == .ready, !isSending, let next = queue.beginNext() else { return }
        await runMessage(next.text, messageID: next.messageID, continuedProcessing: continuedProcessing)
    }

    public func setKeepAwakeEnabled(_ enabled: Bool) { keepAwakeEnabled = enabled }
}

extension AgentConversationModel {
    private func applyIdleTimerState() { host.keepScreenAwake(keepAwakeEnabled && state == .running) }

    private static func describe(_ error: Error) -> String {
        (error as? LocalizedError)?.errorDescription ?? error.localizedDescription
    }

    private func syncForegroundLease() { engine.syncForegroundLease(onScreen: isSessionOnScreen) }

    private func armIdleWatcher() {
        engine.watch { [weak self] in
            await self?.stopIdleEngine()
        }
    }

    func stopIdleEngine() async {
        guard state == .ready, let idleRuntime = runtime else { return }
        let checkpoint = await idleRuntime.checkpoint()
        // An engine that cannot be checkpointed is kept: a restart would open behind the chat.
        guard let checkpoint, state == .ready, engine.retire(idleRuntime, checkpoint: checkpoint) else {
            armIdleWatcher()
            return
        }
        persistence.save(checkpoint: checkpoint, messages: messages)
        await idleRuntime.shutDown()
    }

    private func restartEngine() async -> Bool {
        let startedGeneration = generation
        do {
            guard try await engine.relaunch() else { return runtime != nil }
            guard generation == startedGeneration else { return false }
            engine.markRunning()
            syncForegroundLease()
            armIdleWatcher()
            return true
        } catch {
            guard generation == startedGeneration else { return false }
            append(role: .error, text: Self.describe(error))
            return false
        }
    }

    public func suspend() async {
        suspensions += 1
        guard let runtime else { return }
        if state == .running {
            holdSteers = true
            stopCount += 1
        }
        await runtime.halt()
        await drain(runtime)
        await checkpointNow()
    }

    public func didEnterBackground() async {
        if continuedProcessing?.isActive == true { return }
        await suspend()
    }

    public func checkpointNow() async {
        guard let runtime else { return }
        await persistence.checkpoint(of: runtime, messages: messages)
    }

    private func drain(_ runtime: LocalRuntime) async {
        let events = await runtime.drainEvents()
        guard !events.isEmpty else { return }
        continuedProcessing?.pulse(host.labels.working(events.count))
        var delivered: Set<UUID> = []
        feed.ingest(events, session: currentSessionId, onScreen: isSessionOnScreen) { text in
            guard let item = ledger.claim(text) else { return nil }
            delivered.insert(item.id)
            return item.messageID
        }
        persistence.delivered(delivered, messages: messages)
        guard events.contains(where: { $0.kind == "credentialRequested" || $0.kind == "credentialResolved" }),
              let pending = await runtime.pendingCredentials() else { return }
        interactions.syncCredentials(pending)
    }

    private func append(role: MessageRole, text: String) { feed.append(role: role, text: text) }
}

extension AgentConversationModel {
    /// Pins are kept in the runtime's storage directory, which the host locates.
    public func setMessagePinned(messageId: String, pinned: Bool, storageDirectory: String?) async throws {
        guard let sessionId = currentSessionId, let storageDirectory else {
            throw LocalRuntimeBridgeError.call(host.labels.noSessionToPin)
        }
        if pinned {
            try await host.runtimeBridge.pinMessage(
                storageDir: storageDirectory,
                sessionId: sessionId,
                messageId: messageId,
                pinnedAt: ISO8601DateFormatter().string(from: Date())
            )
            pinnedMessageIds.insert(messageId)
        } else {
            _ = try await host.runtimeBridge.unpinMessage(
                storageDir: storageDirectory, sessionId: sessionId, messageId: messageId
            )
            pinnedMessageIds.remove(messageId)
        }
    }

    public func reloadPinnedMessages(storageDirectory: String?) async {
        guard let sessionId = currentSessionId, let storageDirectory else {
            pinnedMessageIds = []
            return
        }
        let entries = (try? await host.runtimeBridge.listPinnedContext(
            storageDir: storageDirectory, sessionId: sessionId
        )) ?? []
        pinnedMessageIds = Set(entries.compactMap { ($0 as? [String: Any])?["message_id"] as? String })
    }
}
#endif
