import Foundation

/// Whether a saved "recording is active" flag is still believable.
public enum RecordingActivityState: Equatable, Sendable {
    case off
    case live(startedAt: Date)
    case stale(startedAt: Date)

    public var isLive: Bool {
        if case .live = self { return true }
        return false
    }

    public var isStale: Bool {
        if case .stale = self { return true }
        return false
    }
}

/// When a new recording may be started.
public enum RecordingStart {
    /// Not while one is running or still being transcribed.
    public static func isAllowed(isRecording: Bool, isTranscribing: Bool) -> Bool {
        !isRecording && !isTranscribing
    }
}

public enum CapturedAudioRetry {
    public static func canRetryCapturedAudio(
        hasCapturedAudio: Bool,
        isRecording: Bool,
        isMicTesting: Bool,
        isTranscribing: Bool
    ) -> Bool {
        hasCapturedAudio && !isRecording && !isMicTesting && !isTranscribing
    }
}

/// An identifier generated once per installation and kept under a host-chosen key.
public enum InstallationIdentifier {
    public static func value(in defaults: UserDefaults, key: String) -> String {
        if let existing = defaults.string(forKey: key), !existing.isEmpty {
            return existing
        }
        let generated = UUID().uuidString
        defaults.set(generated, forKey: key)
        return generated
    }
}
