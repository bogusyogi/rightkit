import Foundation

/// What the session engine needs from the recording owner.
@MainActor
public protocol RecordingSessionHost: AnyObject {
    var isRecording: Bool { get }
    var recordingSessionID: String? { get }
    var activeCapture: WarmAudioCapture? { get }
    /// The system ended or broke capture: stop keeping the audio, cancelling only if stop fails.
    func finishRecording(source: String) async
    func releaseRecordingAudio()
}

/// What an audio-session event does to a recording. Every path that interrupts one finishes it,
/// which keeps the captured audio.
@MainActor
public enum RecordingSessionResponse {
    public typealias Trace = (_ event: String, _ fields: [String: Any]) -> Void

    /// `AVAudioSession.InterruptionType.began`.
    private static let interruptionBegan: UInt = 1

    public static func interruption(
        _ host: (any RecordingSessionHost)?,
        typeRaw: UInt?,
        suppressedUntil: Date?,
        now: Date = Date(),
        consumeSuppression: () -> Void,
        trace: Trace
    ) async {
        guard let host, host.isRecording, typeRaw == interruptionBegan else { return }
        if let suppressedUntil, now < suppressedUntil {
            consumeSuppression()
            trace("record_self_interrupt_suppressed", ["session_id": host.recordingSessionID ?? ""])
            return
        }
        trace("record_interrupted_by_session", ["session_id": host.recordingSessionID ?? ""])
        await host.finishRecording(source: "interruption")
    }

    /// Only losing the input device ends a recording.
    public static func routeChange(
        _ host: (any RecordingSessionHost)?, reasonRaw: UInt?, trace: Trace
    ) async {
        guard let host, host.isRecording, let reasonRaw,
              AudioRouteChangeReason(rawValue: reasonRaw) == .oldDeviceUnavailable else { return }
        trace("record_route_changed", ["session_id": host.recordingSessionID ?? ""])
        await host.finishRecording(source: "route_changed")
    }

    public static func mediaServicesReset(
        _ host: (any RecordingSessionHost)?, stopIdleCapture: () -> Void
    ) async {
        if let host, host.isRecording {
            await host.finishRecording(source: "media_services_reset")
            return
        }
        stopIdleCapture()
        host?.releaseRecordingAudio()
    }

    /// The system, not this app, took the session away.
    public static func sessionBecameInactive(
        _ host: (any RecordingSessionHost)?, wasSystemDeactivation: Bool
    ) async {
        guard wasSystemDeactivation, let host, host.isRecording else { return }
        await host.finishRecording(source: "audio_session_inactive")
    }
}
