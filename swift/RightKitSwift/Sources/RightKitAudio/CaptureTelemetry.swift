#if os(iOS)
@preconcurrency import AVFoundation
import Foundation

extension WarmAudioCapture {
    /// The telemetry record of one finished capture.
    public func captureSummary(
        levels: (peak: Float, rms: Double, sampleCount: Int),
        sessionID: String,
        source: String,
        attemptIndex: Int
    ) -> [String: Any] {
        var summary = rawHealth.telemetryFields
        summary["attempt_index"] = attemptIndex
        for (key, value) in conversionSummary { summary[key] = value }
        summary["other_audio_playing"] = AVAudioSession.sharedInstance().isOtherAudioPlaying
        summary["actual_input_port_type"] = AVAudioSession.sharedInstance()
            .currentRoute.inputs.first?.portType.rawValue ?? "none"
        for (key, value) in [
            "session_id": sessionID,
            "source": source,
            "samples": levels.sampleCount,
            "duration_ms": Int(Double(levels.sampleCount) / WarmAudioCapture.targetSampleRate * 1000),
            "peak_amplitude": Double(levels.peak),
            "rms": levels.rms,
            "hardware_input_rate": boundInputSampleRate,
            "hardware_channels": Int(boundInputChannelCount),
        ] as [String: Any] { summary[key] = value }
        return summary
    }
}

extension RecordingAudioPolicy {
    /// The audio-session state to attach to a failed recording start.
    public static func startFailureFields() -> [String: Any] {
        let session = AVAudioSession.sharedInstance()
        var fields = lastAttempt.map { telemetryFields(for: $0, outcome: lastOutcome) } ?? [:]
        fields.merge([
            "category": session.category.rawValue,
            "mode": session.mode.rawValue,
            "other_audio_playing": session.isOtherAudioPlaying,
            "route_inputs": session.currentRoute.inputs.map(\.portType.rawValue).joined(separator: ","),
            "route_outputs": session.currentRoute.outputs.map(\.portType.rawValue).joined(separator: ","),
        ]) { _, new in new }
        return fields
    }
}
#endif
