import Foundation

/// Phase of a recording shown on a Live Activity. `idle` means no activity and is never shown.
public enum RecordingActivityPhase: String, Hashable, Sendable {
    case idle
    case recording
    case processing
    case copied
    case ready
    case noSpeech
    case failed
    case cancelled

    public static let lifecycleRules = ActivityLifecycleRules<RecordingActivityPhase>(
        idle: .idle,
        start: .recording,
        failure: .failed,
        terminal: [.copied, .ready, .noSpeech, .failed, .cancelled],
        watchdog: [.recording, .processing],
        transitions: [
            .idle: [.recording],
            .recording: [.processing, .copied, .noSpeech, .failed, .cancelled],
            .processing: [.copied, .ready, .noSpeech, .failed, .cancelled],
            .copied: [.recording],
            .ready: [.recording],
            .noSpeech: [.recording],
            .failed: [.recording],
            .cancelled: [.recording],
        ]
    )
}

/// One-line transcript preview short enough for a Live Activity payload.
public enum RecordingResultPreview {
    public static func text(_ transcript: String?) -> String? {
        guard let transcript else { return nil }
        let normalized = transcript.prefix(512)
            .split(whereSeparator: { $0.isWhitespace }).joined(separator: " ")
        guard !normalized.isEmpty else { return nil }
        if normalized.count > 140 || transcript.count > 512 {
            return String(normalized.prefix(139)) + "…"
        }
        return normalized
    }
}
