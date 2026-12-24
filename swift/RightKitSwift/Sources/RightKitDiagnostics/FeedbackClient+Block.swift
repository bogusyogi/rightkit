import Foundation

extension FeedbackClient {
    /// Posts a report with the sender named by its diagnostics block.
    public func submit(
        channel: String, message: String, diagnostics: FeedbackDiagnosticsBlock, send: Send
    ) async throws -> FeedbackSubmissionOutcome {
        try await submit(
            installID: diagnostics.installId,
            appVersion: diagnostics.appVersion,
            channel: channel,
            message: message,
            diagnostics: diagnostics.renderedText,
            send: send
        )
    }
}
