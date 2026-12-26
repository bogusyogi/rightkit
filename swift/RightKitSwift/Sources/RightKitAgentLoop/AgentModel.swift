import Foundation
import Observation
import RightKitAssistantClient
import RightKitMeshClient
import RightKitPresentation

/// One line of the agent's conversation.
public struct AgentEntry: Identifiable, Equatable, Sendable {
    public enum Kind: Sendable { case owner, agent, note, problem, step, result, stopped }
    public let id = UUID()
    public let kind: Kind
    public let text: String
    public var turnID: String
    public var callID: String? = nil
    public var presentation: ResponseContent? = nil
    public var revision: UInt64 = 1
}

public enum AgentActivity: Equatable, Sendable {
    case awaitingProvider
    case runningTool(String)
    case waitingForApproval
    case finished
    case failed
    case stopped

    public var isActive: Bool {
        switch self {
        case .awaitingProvider, .runningTool, .waitingForApproval: true
        case .finished, .failed, .stopped: false
        }
    }

    /// Active and not held for the owner's approval.
    public var isRunning: Bool { isActive && self != .waitingForApproval }
}

public enum AgentReadiness: Equatable, Sendable {
    case checking
    case notReady(String)
    case ready
}

/// What the app does with each new entry, for example preparing how it is shown.
@MainActor
public protocol AgentEntryRendering: AnyObject {
    func prepare(_ entry: AgentEntry)
}

/// The app's words for what the agent model writes into the conversation and reports.
public struct AgentModelWording: Sendable {
    public var chooseProvider: String
    public var addKey: String
    public var typeModel: String
    public var enterPrices: String
    public var recordUnreadable: String
    public var setCaps: String
    public var endpointNotHTTPS: String
    public var agentOff: String
    public var setCapReason: String
    public var capNotChanged: String
    public var resetRecordReason: String
    public var notApproved: String
    public var queuedSent: @Sendable (_ computer: String, _ text: String) -> String
    public var waitingFor: @Sendable (_ computer: String) -> String
    public var doneOn: @Sendable (_ computer: String) -> String
    public var answeredOn: @Sendable (_ computer: String) -> String
    public var resumedAct: @Sendable (_ computer: String) -> String
    public var resumedAsk: @Sendable (_ computer: String) -> String
    public var noHost: String
    public var stopped: String
    public var keyUnreadable: String
    public var answeredHere: String
    public var attached: @Sendable (_ names: String, _ provider: String) -> String
    /// Sent to the model above the list of attached files.
    public var attachedForModel: String
    public var providerLabel: @Sendable (AgentProviderKind) -> String
    public var stepLabel: @Sendable (_ tool: String) -> String
    public var shortName: @Sendable (Peer) -> String

    public init(
        chooseProvider: String,
        addKey: String,
        typeModel: String,
        enterPrices: String,
        recordUnreadable: String,
        setCaps: String,
        endpointNotHTTPS: String,
        agentOff: String,
        setCapReason: String,
        capNotChanged: String,
        resetRecordReason: String,
        notApproved: String,
        queuedSent: @escaping @Sendable (String, String) -> String,
        waitingFor: @escaping @Sendable (String) -> String,
        doneOn: @escaping @Sendable (String) -> String,
        answeredOn: @escaping @Sendable (String) -> String,
        resumedAct: @escaping @Sendable (String) -> String,
        resumedAsk: @escaping @Sendable (String) -> String,
        noHost: String,
        stopped: String,
        keyUnreadable: String,
        answeredHere: String,
        attached: @escaping @Sendable (String, String) -> String,
        attachedForModel: String,
        providerLabel: @escaping @Sendable (AgentProviderKind) -> String,
        stepLabel: @escaping @Sendable (String) -> String,
        shortName: @escaping @Sendable (Peer) -> String
    ) {
        self.chooseProvider = chooseProvider
        self.addKey = addKey
        self.typeModel = typeModel
        self.enterPrices = enterPrices
        self.recordUnreadable = recordUnreadable
        self.setCaps = setCaps
        self.endpointNotHTTPS = endpointNotHTTPS
        self.agentOff = agentOff
        self.setCapReason = setCapReason
        self.capNotChanged = capNotChanged
        self.resetRecordReason = resetRecordReason
        self.notApproved = notApproved
        self.queuedSent = queuedSent
        self.waitingFor = waitingFor
        self.doneOn = doneOn
        self.answeredOn = answeredOn
        self.resumedAct = resumedAct
        self.resumedAsk = resumedAsk
        self.noHost = noHost
        self.stopped = stopped
        self.keyUnreadable = keyUnreadable
        self.answeredHere = answeredHere
        self.attached = attached
        self.attachedForModel = attachedForModel
        self.providerLabel = providerLabel
        self.stepLabel = stepLabel
        self.shortName = shortName
    }
}

/// The phone agent's state: the conversation, its turns, its readiness and budget, and the questions and
/// requests handed to a computer.
@MainActor @Observable
public final class AgentModel<Responses: AgentEntryRendering> {
    public typealias Entry = AgentEntry
    public typealias Activity = AgentActivity
    public typealias Readiness = AgentReadiness

    public private(set) var entries: [Entry] = []
    public private(set) var currentTurnID: String?
    private var activities: [String: Activity] = [:]
    public let responses: Responses
    public private(set) var busy = false
    public var isWorking: Bool { busy || currentTurnID != nil }
    public private(set) var readiness: Readiness = .checking
    public private(set) var budget: BudgetLedger.Snapshot?

    public let gate: PendingApprovalGate
    public let keys: AgentKeys
    public let ledger: BudgetLedger
    private let preferences: AgentPreferences
    private let lock: any AgentApprovalLock
    private let computers: AgentComputerAccess
    private let assistant: AssistantModel
    private let clientIDPrefix: String
    private let blocklist: AgentBlocklistRules
    private let queue: QueuedAgentTaskStore
    private let pendingAsks: PendingAskStore
    private let system: String
    private let toolSpecs: [AgentToolSpec]
    private let wording: AgentModelWording
    private let toolWording: AgentToolWording
    private let providerWording: AgentWording
    private let discardFiles: @MainActor @Sendable ([URL]) -> Void
    private var turns: [AgentTurn] = []
    private var attached: [AgentAttachment] = []
    private var running: Task<Void, Never>?

    public init(
        preferences: AgentPreferences,
        keys: AgentKeys,
        ledger: BudgetLedger,
        gate: PendingApprovalGate,
        lock: any AgentApprovalLock,
        computers: AgentComputerAccess,
        assistant: AssistantModel,
        clientIDPrefix: String,
        blocklist: AgentBlocklistRules,
        queue: QueuedAgentTaskStore,
        pendingAsks: PendingAskStore,
        system: String,
        tools: [AgentToolSpec],
        wording: AgentModelWording,
        toolWording: AgentToolWording,
        providerWording: AgentWording,
        responses: Responses,
        discardFiles: @escaping @MainActor @Sendable ([URL]) -> Void
    ) {
        self.preferences = preferences
        self.keys = keys
        self.ledger = ledger
        self.gate = gate
        self.lock = lock
        self.computers = computers
        self.assistant = assistant
        self.clientIDPrefix = clientIDPrefix
        self.blocklist = blocklist
        self.queue = queue
        self.pendingAsks = pendingAsks
        self.system = system
        self.toolSpecs = tools
        self.wording = wording
        self.toolWording = toolWording
        self.providerWording = providerWording
        self.responses = responses
        self.discardFiles = discardFiles
    }

    public func refresh() async {
        let snapshot = await ledger.snapshot()
        budget = snapshot
        readiness = currentReadiness(snapshot: snapshot)
    }

    private func currentReadiness(snapshot: BudgetLedger.Snapshot) -> Readiness {
        guard let kind = preferences.providerKind else { return .notReady(wording.chooseProvider) }
        guard keys.hasKey(kind) else { return .notReady(wording.addKey) }
        guard !preferences.modelID.isEmpty else { return .notReady(wording.typeModel) }
        guard preferences.priceInPerMTok > 0, preferences.priceOutPerMTok > 0 else {
            return .notReady(wording.enterPrices)
        }
        if snapshot.unreadable { return .notReady(wording.recordUnreadable) }
        guard snapshot.dailyCapCents != nil, snapshot.monthlyCapCents != nil else {
            return .notReady(wording.setCaps)
        }
        guard URL(string: preferences.endpointURL(for: kind))?.scheme?.lowercased() == "https" else {
            return .notReady(wording.endpointNotHTTPS)
        }
        guard preferences.isEnabled else { return .notReady(wording.agentOff) }
        return .ready
    }

    public func setCaps(dailyCents: Int, monthlyCents: Int) async -> String? {
        let current = await ledger.snapshot()
        let raises = dailyCents > (current.dailyCapCents ?? 0) || monthlyCents > (current.monthlyCapCents ?? 0)
        if raises {
            guard await lock.approve(reason: wording.setCapReason) else {
                return wording.capNotChanged
            }
        }
        do { try await ledger.setCaps(dailyCents: dailyCents, monthlyCents: monthlyCents) } catch {
            return error.localizedDescription
        }
        await refresh()
        return nil
    }

    public func resetUnreadableBudget() async -> String? {
        guard await lock.approve(reason: wording.resetRecordReason) else { return wording.notApproved }
        do { try await ledger.resetUnreadable() } catch { return error.localizedDescription }
        await refresh()
        return nil
    }

    public func saveKey(_ key: String, for kind: AgentProviderKind) async -> String? {
        do { try keys.save(key, for: kind) } catch { return error.localizedDescription }
        await refresh()
        return nil
    }

    /// Nil once the key is gone; otherwise why it may still be stored. The agent stops either way.
    public func removeKey(for kind: AgentProviderKind) async -> String? {
        var failure: String?
        do { try keys.remove(kind) } catch { failure = error.localizedDescription }
        stop()
        await refresh()
        return failure
    }

    public func send(_ text: String, files: [AgentAttachment] = []) {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, !busy else { return }
        let turn = UUID().uuidString
        currentTurnID = turn
        activities[turn] = .awaitingProvider
        running = Task { await run(trimmed, files: files, turn: turn) }
    }

    public var canAskComputer: Bool { assistant.canAsk }

    public func submit(_ text: String) {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, !busy, currentTurnID == nil else { return }
        let turn = UUID().uuidString
        currentTurnID = turn
        activities[turn] = .awaitingProvider
        running = Task {
            _ = await assistant.resolveHost()
            if assistant.canAsk {
                busy = true
                await runAsk(trimmed, turn: turn)
            } else if assistant.canAct {
                busy = true
                await runAct(trimmed, turn: turn)
            } else {
                await run(trimmed, turn: turn)
            }
        }
    }

    public func flushQueued() async {
        guard !busy else { return }
        for task in queue.load() {
            guard let peer = await assistant.resolveHost(),
                  task.acting ? assistant.canAct : assistant.canAsk else { return }
            let turn = UUID().uuidString
            do {
                let started: String
                if task.acting {
                    let begun = try await assistant.startAct(
                        task.text, clientID: clientIDPrefix + UUID().uuidString.replacingOccurrences(of: "-", with: ""), target: nil)
                    started = begun.task
                } else {
                    let prepared = try await assistant.prepareAsk()
                    started = try await assistant.startAsk(prepared, question: task.text)
                }
                pendingAsks.add(PendingAsk(task: started, peerID: peer.id, started: .now, acting: task.acting))
                queue.remove(id: task.id)
                assistant.noteRunner(peer)
                add(Entry(kind: .note, text: wording.queuedSent(wording.shortName(peer), task.text), turnID: turn))
                activities[turn] = .finished
            } catch {
                if Self.isFinal(error) { queue.remove(id: task.id) }
                return
            }
        }
    }

    public func ask(_ text: String) {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, !busy else { return }
        let turn = UUID().uuidString
        currentTurnID = turn
        activities[turn] = .runningTool("ask_computer")
        running = Task { await runAsk(trimmed, turn: turn) }
    }

    public var canActOnComputer: Bool { assistant.canAct }

    public func act(_ text: String) {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, !busy else { return }
        let turn = UUID().uuidString
        currentTurnID = turn
        activities[turn] = .runningTool("act_computer")
        running = Task { await runAct(trimmed, turn: turn) }
    }

    private func runAct(_ text: String, turn: String) async {
        busy = true
        defer { busy = false; running = nil }
        add(Entry(kind: .owner, text: text, turnID: turn))
        let clientID = clientIDPrefix + UUID().uuidString.replacingOccurrences(of: "-", with: "")
        var begun: (task: String, peer: Peer)?
        let target = assistant.selectedTarget
        do {
            let started = try await assistant.startAct(text, clientID: clientID, target: target)
            begun = started
            activeAsk = started.task
            pendingAsks.add(PendingAsk(task: started.task, peerID: started.peer.id, started: .now, acting: true))
            var saidWaiting = false
            let answer = try await assistant.answer(task: started.task, peer: started.peer, acting: true) { status in
                if status == "waiting-device", !saidWaiting {
                    saidWaiting = true
                    self.add(Entry(kind: .note,
                                   text: self.wording.waitingFor(target?.name ?? self.wording.shortName(started.peer)),
                                   turnID: turn))
                }
            }
            assistant.noteRunner(started.peer)
            add(Entry(kind: .agent, text: answer, turnID: turn))
            add(Entry(kind: .note,
                      text: wording.doneOn(target?.name ?? wording.shortName(started.peer)),
                      turnID: turn))
            settle(turn, .finished)
            endAsk(started.task)
        } catch {
            if error is CancellationError || Task.isCancelled {
                if let begun {
                    let assistant = self.assistant
                    Task { await assistant.cancelAct(task: begun.task, peer: begun.peer) }
                    endAsk(begun.task)
                }
                add(Entry(kind: .stopped, text: wording.stopped, turnID: turn))
                settle(turn, .stopped)
            } else {
                problem(error.localizedDescription, turn: turn)
                settle(turn, .failed)
                if let begun, Self.isFinal(error) { endAsk(begun.task) } else { activeAsk = nil }
            }
        }
    }

    private var activeAsk: String?

    private func runAsk(_ text: String, turn: String) async {
        busy = true
        defer { busy = false; running = nil }
        add(Entry(kind: .owner, text: text, turnID: turn))
        var prepared: PreparedAsk?
        var task: String?
        do {
            let chosen = try await assistant.prepareAsk()
            prepared = chosen
            let started = try await assistant.startAsk(chosen, question: text)
            task = started
            activeAsk = started
            pendingAsks.add(PendingAsk(task: started, peerID: chosen.peer.id, started: .now))
            let answer = try await assistant.answer(task: started, peer: chosen.peer)
            assistant.noteRunner(chosen.peer)
            add(Entry(kind: .agent, text: answer, turnID: turn))
            add(Entry(kind: .note,
                      text: wording.answeredOn(wording.shortName(chosen.peer)),
                      turnID: turn))
            settle(turn, .finished)
            endAsk(started)
        } catch {
            if error is CancellationError || Task.isCancelled {
                if let prepared {
                    let assistant = self.assistant
                    let known = task
                    Task { await assistant.cancelAsk(task: known, prepared: prepared) }
                }
                if let task { endAsk(task) } else { activeAsk = nil }
                add(Entry(kind: .stopped, text: wording.stopped, turnID: turn))
                settle(turn, .stopped)
            } else {
                problem(error.localizedDescription, turn: turn)
                settle(turn, .failed)
                if let task, Self.isFinal(error) { endAsk(task) } else { activeAsk = nil }
            }
        }
    }

    private func endAsk(_ task: String) {
        activeAsk = nil
        pendingAsks.remove(task: task)
    }

    private static func isFinal(_ error: Error) -> Bool {
        (error as? ChatError).map { !$0.retryable } ?? false
    }

    private var shownAnswers: Set<String> = []

    public func showAnswer(task: String, acting: Bool = false) async {
        guard task != activeAsk, !shownAnswers.contains(task) else { return }
        shownAnswers.insert(task)
        let turn = UUID().uuidString
        let named = assistant.peer(deviceID: pendingAsks.entry(task: task)?.peerID)
        let found: Peer?
        if let named { found = named } else { found = await assistant.resolveHost() }
        do {
            guard let peer = found else {
                throw ChatError(code: "no_host", message: wording.noHost, retryable: true)
            }
            let answer = try await assistant.answer(task: task, peer: peer, acting: acting)
            add(Entry(kind: .note,
                      text: acting ? wording.resumedAct(wording.shortName(peer))
                                   : wording.resumedAsk(wording.shortName(peer)),
                      turnID: turn))
            add(Entry(kind: .agent, text: answer, turnID: turn))
            activities[turn] = .finished
            pendingAsks.remove(task: task)
        } catch {
            problem(error.localizedDescription, turn: turn)
            activities[turn] = .failed
            if Self.isFinal(error) { pendingAsks.remove(task: task) }
        }
    }

    public func resumePendingAsks() async {
        for pending in pendingAsks.load() { await showAnswer(task: pending.task, acting: pending.acting) }
    }

    public func activity(of turn: String) -> Activity? {
        guard let state = activities[turn] else { return nil }
        if case .runningTool = state, turn == currentTurnID, !gate.pending.isEmpty { return .waitingForApproval }
        return state
    }

    private func settle(_ turn: String, _ state: Activity) {
        activities[turn] = state
        if currentTurnID == turn { currentTurnID = nil }
    }

    private func add(_ entry: Entry) {
        entries.append(entry)
        responses.prepare(entry)
    }

    public func stop() {
        running?.cancel()
        gate.declineAll()
    }

    private func threadText() -> String {
        entries.suffix(40).compactMap { entry -> String? in
            switch entry.kind {
            case .owner: "owner: " + entry.text
            case .agent: "agent: " + entry.text
            default: nil
            }
        }.joined(separator: "\n")
    }

    private func problem(_ text: String, turn: String) { add(Entry(kind: .problem, text: text, turnID: turn)) }

    private func run(_ text: String, files: [AgentAttachment] = [], turn: String) async {
        await refresh()
        guard readiness == .ready, let kind = preferences.providerKind, let key = keys.read(kind) else {
            if case .notReady(let why) = readiness { problem(why, turn: turn) } else { problem(wording.keyUnreadable, turn: turn) }
            discardFiles(files.filter(\.temporary).map(\.url))
            settle(turn, .failed)
            return
        }
        let provider: any AgentProvider = switch kind {
        case .anthropic: AnthropicProvider(apiKey: key, endpoint: AgentProviderKind.anthropic.defaultEndpoint, wording: providerWording)
        case .openAICompatible: OpenAICompatProvider(apiKey: key, endpoint: preferences.endpointURL(for: kind), wording: providerWording)
        }
        let loop = AgentLoop(provider: provider, ledger: ledger, model: preferences.modelID,
                             priceInPerMTok: preferences.priceInPerMTok, priceOutPerMTok: preferences.priceOutPerMTok,
                             system: system)
        let providerLabel = wording.providerLabel(kind)
        let tools = AgentTools(computers: computers, gate: gate, blocklist: blocklist, queue: queue,
                               wording: toolWording, shareChatText: preferences.shareChat,
                               providerLabel: providerLabel,
                               files: attached + files,
                               thread: { [weak self] in self?.threadText() ?? "" })
        busy = true
        var spent: [AgentAttachment] = []
        defer {
            let ids = Set(spent.map(\.id))
            attached.removeAll { ids.contains($0.id) }
            discardFiles(spent.map(\.url))
            busy = false
            running = nil
        }
        add(Entry(kind: .owner, text: text, turnID: turn))
        add(Entry(kind: .note, text: wording.answeredHere, turnID: turn))
        var message = text
        if !files.isEmpty {
            attached += files
            let names = files.map(\.name).joined(separator: ", ")
            add(Entry(kind: .note, text: wording.attached(names, providerLabel), turnID: turn))
            message += "\n\n" + wording.attachedForModel + "\n"
                + files.map { "file=\($0.id) name=\($0.name)" }.joined(separator: "\n")
        }
        turns.append(.user(message))
        for _ in 0..<AgentLoop.maxSteps {
            let reply: AgentReply
            activities[turn] = .awaitingProvider
            do {
                reply = try await loop.step(turns: turns, tools: toolSpecs)
            } catch {
                if error is CancellationError || Task.isCancelled {
                    add(Entry(kind: .stopped, text: wording.stopped, turnID: turn))
                    settle(turn, .stopped)
                    await refresh()
                    return
                }
                problem(error.localizedDescription, turn: turn)
                settle(turn, .failed)
                await refresh()
                return
            }
            if !reply.text.isEmpty || !reply.calls.isEmpty { turns.append(.assistant(text: reply.text, calls: reply.calls)) }
            if !reply.text.isEmpty { add(Entry(kind: .agent, text: reply.text, turnID: turn)) }
            if reply.calls.isEmpty { settle(turn, .finished); await refresh(); return }
            for call in reply.calls {
                add(Entry(kind: .step, text: wording.stepLabel(call.name), turnID: turn, callID: call.id))
                activities[turn] = .runningTool(call.name)
                let outcome = await tools.run(call)
                spent += outcome.spent
                if let presentation = outcome.presentation {
                    add(Entry(kind: .result, text: outcome.text, turnID: turn, callID: call.id, presentation: presentation))
                }
                if let note = outcome.note { add(Entry(kind: .note, text: note, turnID: turn, callID: call.id)) }
                turns.append(.toolResult(callID: call.id, name: call.name, text: outcome.text))
            }
            if Task.isCancelled {
                add(Entry(kind: .stopped, text: wording.stopped, turnID: turn))
                settle(turn, .stopped)
                await refresh()
                return
            }
        }
        problem(AgentError.tooManySteps.localizedDescription, turn: turn)
        settle(turn, .failed)
        await refresh()
    }
}
