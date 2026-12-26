#if !os(watchOS)
import Foundation
import Observation

@MainActor
public struct AgentInstructionOrigin<Message: AgentSessionMessage, Totals: AgentSessionUsageTotals> {
    public let store: AgentSessionStore<Message, Totals>
    public let sessionId: String

    public init(store: AgentSessionStore<Message, Totals>, sessionId: String) {
        self.store = store
        self.sessionId = sessionId
    }

    public var instructions: [QueuedInstruction] { store.record(id: sessionId)?.pendingInstructions ?? [] }

    @discardableResult
    public func edit(_ body: (inout [QueuedInstruction]) -> Void) -> Bool {
        var pending = instructions
        body(&pending)
        store.saveQueue(id: sessionId, instructions: pending)
        return store.lastError == nil
    }

    public func addSteer(_ item: QueuedInstruction) -> Bool {
        edit { pending in
            let index = pending.lastIndex { $0.stage != nil }.map { $0 + 1 } ?? 0
            pending.insert(item, at: index)
        }
    }

    public func set(_ stage: QueuedInstruction.Stage, for ids: Set<UUID>) {
        edit { pending in
            for index in pending.indices where ids.contains(pending[index].id) { pending[index].stage = stage }
        }
    }

    public func discard(_ id: UUID) {
        edit { pending in pending.removeAll { $0.id == id } }
    }

    public func recover(draft: String) {
        let sent = Set(store.record(id: sessionId)?.messages.map(\.id) ?? [])
        edit { pending in
            pending.removeAll { item in
                item.stage != nil && (sent.contains(item.messageID) || (item.stage == .returning && draft.contains(item.text)))
            }
            for index in pending.indices where pending[index].stage != nil { pending[index].stage = .steer }
        }
    }
}

@MainActor
@Observable
public final class AgentInstructionQueue<Message: AgentSessionMessage, Totals: AgentSessionUsageTotals> {
    public init() {}

    public private(set) var isPaused = false
    private var inFlight: UUID?
    private var liveSteers: Set<UUID> = []
    private var bound: AgentInstructionOrigin<Message, Totals>?

    public var items: [QueuedInstruction] { bound?.instructions.filter { $0.isWaiting && $0.id != inFlight } ?? [] }
    public var count: Int { items.count }
    public var isEmpty: Bool { items.isEmpty }
    public var hasSteers: Bool { items.contains { liveSteers.contains($0.id) } }

    public func reset(store: AgentSessionStore<Message, Totals>, sessionId: String, draft: String) {
        inFlight = nil
        liveSteers = []
        let origin = AgentInstructionOrigin(store: store, sessionId: sessionId)
        origin.recover(draft: draft)
        bound = origin
        isPaused = !items.isEmpty
    }

    public func clear() {
        inFlight = nil
        liveSteers = []
        bound = nil
    }

    public func enqueue(_ text: String) {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        bound?.edit { $0.append(QueuedInstruction(text: trimmed)) }
    }

    public func markLive(_ ids: Set<UUID>) { liveSteers.formUnion(ids) }

    public func takeSteers() -> [QueuedInstruction] {
        let taken = items.filter { liveSteers.contains($0.id) }
        liveSteers = []
        return taken
    }

    public func update(id: UUID, text: String) {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        bound?.edit { pending in
            guard let index = pending.firstIndex(where: { $0.id == id }) else { return }
            pending[index].text = trimmed
        }
    }

    public func remove(id: UUID) {
        liveSteers.remove(id)
        bound?.discard(id)
    }

    public func resume() {
        isPaused = false
    }

    public func pauseForInterrupt() {
        isPaused = true
    }

    public func beginNext() -> QueuedInstruction? {
        let waiting = items
        guard inFlight == nil,
              let next = waiting.first(where: { liveSteers.contains($0.id) }) ?? waiting.first else { return nil }
        inFlight = next.id
        liveSteers.remove(next.id)
        return next
    }

    public func settleInFlight(succeeded: Bool) {
        guard let id = inFlight else { return }
        inFlight = nil
        if succeeded { bound?.discard(id) }
    }

    public func concludeTurn(succeeded: Bool) -> Bool {
        if !succeeded { isPaused = true }
        return succeeded
    }
}
#endif
