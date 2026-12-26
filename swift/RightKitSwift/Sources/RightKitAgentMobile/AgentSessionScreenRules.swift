#if !os(watchOS)
// What a session screen decides, apart from the engine it runs on.
import Foundation
import RightKitAgentClient

@MainActor
enum AgentSessionScreenRules {
    /// The Live Activity shows busy only while a turn runs.
    static func isActivityBusy(_ state: AgentConversationModel.State) -> Bool { state == .running }

    /// Another conversation takes over the Live Activity; only a saved one has a draft and a status to show.
    static func conversationChanged(
        to id: String?, rebind: (String?) -> Void, loadDraft: (String) -> Void, publish: () -> Void
    ) {
        rebind(id)
        guard let id else { return }
        loadDraft(id)
        publish()
    }

    /// The saved chat a failure can retry: the open one, while it is still in the library.
    static func retryableRecord(
        currentSessionID: String?, sessions: AgentSessionStore<TranscriptMessage, UsageState>
    ) -> AgentSessionRecord<TranscriptMessage, UsageState>? {
        currentSessionID.flatMap { sessions.record(id: $0) }
    }
}

#if os(iOS) || os(macOS)
extension AgentSessionScreenModel {
    public func retryableRecord(
        _ sessions: AgentSessionStore<TranscriptMessage, UsageState>
    ) -> AgentSessionRecord<TranscriptMessage, UsageState>? {
        AgentSessionScreenRules.retryableRecord(currentSessionID: model.currentSessionId, sessions: sessions)
    }
}
#endif
#endif
