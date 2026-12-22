#if os(iOS)
@preconcurrency import AVFoundation
import Foundation

/// A short throwaway recording that proves the microphone works & drives a level meter.
@MainActor
public final class MicrophoneTestRecorder {
    private var recorder: AVAudioRecorder?

    public init() {}

    /// Activates the session & records into a new temporary file.
    public func start(fileNamePrefix: String = "mic-test") throws -> URL {
        let session = AVAudioSession.sharedInstance()
        try session.setCategory(.playAndRecord, mode: .default, options: [.defaultToSpeaker, .allowBluetoothHFP])
        try? session.setPreferredSampleRate(16_000)
        try? session.setPreferredInputNumberOfChannels(1)
        try session.setActive(true)

        let url = FileManager.default.temporaryDirectory
            .appendingPathComponent("\(fileNamePrefix)-\(UUID().uuidString).caf")
        let settings: [String: Any] = [
            AVFormatIDKey: Int(kAudioFormatLinearPCM),
            AVLinearPCMBitDepthKey: 16,
            AVLinearPCMIsBigEndianKey: false,
            AVLinearPCMIsFloatKey: false,
            AVSampleRateKey: 16_000,
            AVNumberOfChannelsKey: 1,
        ]

        let recorder = try AVAudioRecorder(url: url, settings: settings)
        recorder.isMeteringEnabled = true
        recorder.record()
        self.recorder = recorder
        return url
    }

    /// 0...1 from the average power, or nil when nothing is recording.
    public func level() -> Double? {
        guard let recorder else { return nil }
        recorder.updateMeters()
        let power = max(-60, min(0, Double(recorder.averagePower(forChannel: 0))))
        return min(max((power + 60) / 60, 0), 1)
    }

    public func stop() {
        recorder?.stop()
        recorder = nil
    }

    public func deactivateSession() {
        try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
    }
}
#endif
