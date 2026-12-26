#if !os(watchOS)
// A session's transcript as a Live Activity. The host supplies the bot, the wording and the coordinator.
import RightKitLiveActivity

extension SessionActivityStatus {
    public init(_ activity: TranscriptActivity, labels: SessionActivityLabels) {
        switch activity {
        case let .waiting(interaction):
            let request: SessionActivityRequest
            switch interaction.kind {
            case .toolApproval: request = .toolApproval
            case .plan: request = .plan
            case .question: request = .question
            }
            self = .pending(
                requestID: interaction.id, title: interaction.title, detail: interaction.detail,
                request: request, labels: labels)
        case let .working(lastText):
            self = .busy(lastText, labels: labels)
        case .idle:
            self = .idle
        }
    }
}

#if canImport(ActivityKit) && os(iOS)
extension SessionActivityAdapter {
    public func publish(
        messages: [TranscriptMessage], busy: Bool, bot: AgentActivityBot, labels: SessionActivityLabels
    ) {
        publish(SessionActivityStatus(TranscriptActivity.of(messages, busy: busy), labels: labels), bot: bot)
    }
}

extension SessionViewModel {
    /// Shows this session as a Live Activity for as long as the model lives. `attach` returns the coordinator
    /// observing the adapter; `publish` runs on every transcript change.
    public func showLiveActivity(
        attach: (SessionActivityAdapter) -> AnyObject,
        publish: @escaping @MainActor (SessionActivityAdapter, [TranscriptMessage], Bool) -> Void
    ) {
        let adapter = SessionActivityAdapter(sessionID: sessionId) { [weak self] requestID, choice in
            await self?.respond(requestID: requestID, choice: choice)
        }
        let coordinator = attach(adapter)
        onTranscriptChange = { messages, active in
            withExtendedLifetime(coordinator) {
                publish(adapter, messages, active)
            }
        }
    }
}
#endif
#endif
