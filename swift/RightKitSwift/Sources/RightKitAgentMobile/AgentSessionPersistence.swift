#if !os(watchOS)
import Foundation
import RightKitAgentClient

extension TranscriptMessage: AgentSessionMessage {
    public var userText: String? { role == .user ? text : nil }
}

extension UsageState: AgentSessionUsageTotals {
    public var isEmpty: Bool { self == .empty }
}

/// The open session's writes to the store, and the notices raised while it is off screen.
@MainActor
final class LocalSessionPersistence {
    private var store: AgentSessionStore<TranscriptMessage, UsageState>?
    private var sessionId: String?
    private var providerLabel = ""
    /// Checkpoints in the order they were asked for: one answered late never replaces a newer one.
    private var asked = 0
    private var kept: [String: Int] = [:]
    private let host: AgentConversationHost

    init(host: AgentConversationHost) {
        self.host = host
    }

    func bind(store: AgentSessionStore<TranscriptMessage, UsageState>, sessionId: String, providerLabel: String) {
        self.store = store
        self.sessionId = sessionId
        self.providerLabel = providerLabel
    }

    var origin: AgentInstructionOrigin<TranscriptMessage, UsageState>? {
        guard let store, let sessionId else { return nil }
        return AgentInstructionOrigin(store: store, sessionId: sessionId)
    }

    func delivered(_ ids: Set<UUID>, messages: [TranscriptMessage]) {
        guard let store, let sessionId, !ids.isEmpty else { return }
        store.deliverInstructions(id: sessionId, delivered: ids, messages: messages)
    }

    /// The chat and its messages are read together, before the wait: another chat may be open by the time
    /// the engine answers. An engine that answers nothing leaves the stored checkpoint.
    func checkpoint(of runtime: LocalRuntime, messages: [TranscriptMessage]) async {
        guard let store, let sessionId else { return }
        asked += 1
        let order = asked
        let checkpoint = await runtime.checkpoint()
        guard order > kept[sessionId, default: 0] else { return }
        kept[sessionId] = order
        store.checkpoint(
            id: sessionId, checkpointJson: checkpoint ?? store.record(id: sessionId)?.checkpointJson,
            messages: messages)
    }

    func save(checkpoint: String?, messages: [TranscriptMessage]) {
        if let store, let sessionId {
            asked += 1
            kept[sessionId] = asked
            store.checkpoint(id: sessionId, checkpointJson: checkpoint, messages: messages)
        }
    }

    func recordUsage(_ event: ProtocolEvent, session id: String?) {
        let usage = UsageState(
            promptTokens: event.promptTokens ?? 0,
            completionTokens: event.completionTokens ?? 0,
            cacheReadTokens: event.cacheReadTokens ?? 0,
            cacheCreationTokens: event.cacheCreationTokens ?? 0,
            costUsd: event.costUsd
        )
        guard let id else { return }
        store?.recordUsage(id: id, totals: usage, providerLabel: providerLabel)
    }

    func notifyTurnCompleted(onScreen: Bool) async {
        guard shouldNotify(onScreen: onScreen), let id = sessionId else { return }
        let title = store?.record(id: id)?.title ?? host.labels.untitledChat
        await host.notify(id, title, .turnCompleted)
    }

    func notifyIfInputNeeded(_ event: ProtocolEvent, onScreen: Bool) {
        if shouldNotify(onScreen: onScreen),
           ["toolApprovalRequested", "userQuestionAsked", "planPresented"].contains(event.kind),
           let notifyId = sessionId {
            let notifyTitle = store?.record(id: notifyId)?.title ?? host.labels.untitledChat
            let notify = host.notify
            Task { await notify(notifyId, notifyTitle, .needsInput) }
        }
    }

    private func shouldNotify(onScreen: Bool) -> Bool {
        !onScreen || !host.isAppActive()
    }
}
#endif
