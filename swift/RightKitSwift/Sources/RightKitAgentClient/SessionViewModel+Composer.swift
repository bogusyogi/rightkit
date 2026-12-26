#if !os(watchOS)
import RightKitStore

extension SessionViewModel {
    /// Sends and reports whether the send added no error to the transcript.
    public func sendReportingFailure(text: String) async -> Bool {
        let countBeforeSend = msgs.count
        await send(text: text)
        return !msgs.dropFirst(countBeforeSend).contains { $0.role == .error }
    }

    /// Sends from a composer. A message is refused, not queued, while a turn is active.
    public func sendFromComposer(
        text: String, turnActiveMessage: String, failedMessage: String
    ) async -> ComposerSendResult {
        guard !isTurnActive else { return .failed(message: turnActiveMessage) }
        return await sendReportingFailure(text: text) ? .sent : .failed(message: failedMessage)
    }
}
#endif
