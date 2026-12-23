extension SessionViewModel {
    /// Sends and reports whether the send added no error to the transcript.
    public func sendReportingFailure(text: String) async -> Bool {
        let countBeforeSend = msgs.count
        await send(text: text)
        return !msgs.dropFirst(countBeforeSend).contains { $0.role == .error }
    }
}
