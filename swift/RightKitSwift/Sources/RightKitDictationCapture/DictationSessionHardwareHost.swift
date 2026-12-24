#if os(iOS)
import RightKitHotkeys
import RightKitVoiceCommand

/// Hardware keys and the middle button drive the same dictation session the screen and shortcuts do.
@MainActor
public final class DictationSessionHardwareHost<Session: DictationSessionModel & DictationShortcutHost>:
    HardwareRecordingHost
{
    private let session: Session

    public init(_ session: Session) {
        self.session = session
    }

    public var isCaptureRecording: Bool { session.isRecording }
    public var isCaptureTranscribing: Bool { session.isTranscribing }
    public var captureSessionID: String? { session.currentSessionID }
    public func startCapture() async { await session.startRecording() }
    public func stopCapture() async { await session.stopRecordingFromShortcut() }
    public func cancelCapture() async { await session.cancelRecording() }
    public func toggleCapture() async { await session.toggleRecording() }
}
#endif
