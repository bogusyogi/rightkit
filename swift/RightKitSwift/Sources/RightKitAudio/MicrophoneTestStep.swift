/// Whether a setup page change should start or stop the microphone test.
public enum MicrophoneTestStepAction: Equatable, Sendable {
    case start
    case stop
    case unchanged

    /// Entering the microphone page starts the test only with permission already granted, so it never
    /// raises the system prompt. Leaving for any other page stops a running test.
    public static func onPageChange(isMicrophonePage: Bool, permissionGranted: Bool, isTesting: Bool) -> Self {
        if isMicrophonePage { return permissionGranted && !isTesting ? .start : .unchanged }
        return isTesting ? .stop : .unchanged
    }
}
