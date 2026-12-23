import Foundation

/// Elapsed time as the Watch shows it.
public enum WatchElapsedText {
    /// `mm:ss`, truncating and never negative. With `showsHours` an hour or more reads `h:mm:ss`;
    /// without it the minutes keep counting.
    public static func text(_ seconds: TimeInterval, showsHours: Bool) -> String {
        let total = max(0, Int(seconds.rounded(.down)))
        if showsHours, total >= 3600 {
            return String(format: "%d:%02d:%02d", total / 3600, (total / 60) % 60, total % 60)
        }
        return String(format: "%02d:%02d", total / 60, total % 60)
    }
}

/// Whether the phone warms its transcriber when the Watch says a recording is coming.
public enum WatchPrewarmPolicy {
    /// The wake-hint hook: warms unless the host is saving resources, and reports a skipped warm
    /// with the Watch's phase.
    public static func wakeHint(
        prefersReducedUsage: @escaping @Sendable () -> Bool,
        deferred: @escaping @Sendable (_ phase: String) -> Void,
        warm: @escaping @Sendable () async -> Void
    ) -> @Sendable (String) -> Void {
        { phase in
            guard !prefersReducedUsage() else {
                deferred(phase)
                return
            }
            Task { await warm() }
        }
    }
}

extension WatchRecordingInbox {
    /// Records a finished transcription: keeps its last error, tells the Watch, then traces it.
    public func deliver(
        _ notice: WatchTranscriptionNotice,
        transport: any WatchMessageTransport,
        trace: (_ event: String, _ fields: [String: Any]) -> Void
    ) {
        if let lastError = notice.lastError { storage.lastError = lastError }
        sendProcessingResult(
            recordingID: notice.recordingID,
            succeeded: notice.succeeded,
            message: notice.message,
            preview: notice.preview,
            transport: transport
        )
        trace(notice.event, notice.fields)
    }
}
