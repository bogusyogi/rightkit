import Foundation
#if os(iOS)
import UIKit
#endif

extension RecordingCheckpointStore {
    /// Saves the newest interrupted recording's journal as audio, off the caller's actor. The journal
    /// is removed only after the audio file exists.
    public func recoverInterrupted(
        excluding activeSessionIDs: Set<String>,
        into saved: SavedAudioStore,
        sessionPrefix: String = "recovered-"
    ) async -> URL? {
        await Task.detached(priority: .utility) { () -> URL? in
            self.recoverInterrupted(excluding: activeSessionIDs) { samples, sessionID in
                saved.save(samples: samples, sessionID: sessionPrefix + sessionID)
            }
        }.value
    }
}

#if os(iOS)
extension RecordingAudioPolicy {
    /// Whether the app is frontmost. Not for app extensions.
    @available(iOSApplicationExtension, unavailable)
    @MainActor
    public static func isAppActive() -> Bool {
        UIApplication.shared.applicationState == .active
    }
}

extension RecordingSessionErrorPolicy {
    /// The retry and activation rules of ``CaptureRecoveryRules``.
    public static var captureRecovery: RecordingSessionErrorPolicy {
        RecordingSessionErrorPolicy(
            isRetryable: { CaptureRecoveryRules.isRetryable($0) },
            activationFailureCodes: [
                CaptureRecoveryRules.sessionActivationContendedCode,
                CaptureRecoveryRules.failedInitializationCode,
                CaptureRecoveryRules.cannotInterruptOthersCode,
            ],
            cannotInterruptOthersCode: CaptureRecoveryRules.cannotInterruptOthersCode
        )
    }
}

extension WarmAudioCapture {
    public var meterReading: RecordingMeterReading {
        let speech = speechActivity
        return RecordingMeterReading(
            sampleCount: sampleCount,
            level: latestLevel,
            elapsedMs: rawHealth.elapsedMs,
            heardSpeech: speech.heardSpeech,
            lastSpeechAt: speech.lastSpeechAt
        )
    }

    /// Stops the capture and returns every sample with its telemetry record. Levels are read first:
    /// stopping releases what they are computed from.
    public func drain(
        sessionID: String,
        source: String,
        attemptIndex: Int
    ) -> (samples: [Float], summary: [String: Any]) {
        let levels = captureLevelSummary
        let samples = stopAndReturnSamples()
        return (samples, captureSummary(
            levels: levels, sessionID: sessionID, source: source, attemptIndex: attemptIndex
        ))
    }
}
#endif
