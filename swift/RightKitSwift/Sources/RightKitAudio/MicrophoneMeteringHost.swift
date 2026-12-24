#if os(iOS)
import Foundation

/// A ``MicrophoneTestHost`` that also meters the recording in progress. The host supplies the
/// screen state, one meter each for recording and test, and the test recorder; permission, both
/// meters, the test file and its removal are handled here.
@MainActor
public protocol MicrophoneMeteringHost: MicrophoneTestHost {
    var microphonePermission: MicrophonePermission.State { get set }
    var meterPoll: MicrophoneLevelMeter { get }
    var micTestMeter: MicrophoneLevelMeter { get }
    var micTest: MicrophoneTestRecorder { get }
    var testRecordingPrefix: String { get }
    /// The level of the recording in progress, as its owner published it.
    var recordingMicLevel: Double { get }
}

public extension MicrophoneMeteringHost {
    func refreshMicrophonePermission() {
        microphonePermission = MicrophonePermission.current
    }

    func requestMicrophonePermission() async -> Bool {
        let granted = await MicrophonePermission.request()
        refreshMicrophonePermission()
        return granted
    }

    func removeCapturedAudio(at url: URL) {
        try? FileManager.default.removeItem(at: url)
        if latestAudioURL == url {
            latestAudioURL = nil
        }
    }

    func startMeterPolling() {
        stopMeterPolling()
        meterPoll.start(
            source: { [weak self] in self?.recordingMicLevel },
            current: { [weak self] in self?.micLevel ?? 0 },
            publish: { [weak self] in self?.micLevel = $0 }
        )
    }

    func stopMeterPolling() {
        meterPoll.stop()
        micLevel = 0
    }

    func startMicTestMetering() {
        stopMicTestMetering()
        micTestMeter.start(
            source: { [weak self] in self?.micTest.level() },
            current: { [weak self] in self?.micLevel ?? 0 },
            publish: { [weak self] in self?.micLevel = $0 }
        )
    }

    func stopMicTestMetering() {
        micTestMeter.stop()
        micLevel = 0
    }

    func stopMetering() {
        stopMeterPolling()
        stopMicTestMetering()
    }

    func startTestRecording() throws -> URL {
        try micTest.start(fileNamePrefix: testRecordingPrefix)
    }

    func stopTestRecording() {
        micTest.stop()
        micTest.deactivateSession()
    }
}
#endif
