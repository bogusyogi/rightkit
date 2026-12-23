#if canImport(AVFoundation)
import AVFoundation

public enum RightKitOneShotSoundError: Error, Equatable, Sendable {
    /// The system refused to start playback.
    case notStarted
    /// Playback was still running five seconds past the file's duration.
    case stalled
}

/// Plays a short sound file once, for cues such as a session chime. The counterpart of
/// `rightkit_audio::play_once`. On iOS the audio session category stays the host's choice.
public enum RightKitOneShotSound {
    /// Returns when the sound has finished. Cancelling the calling task stops it.
    @MainActor
    public static func play(contentsOf url: URL) async throws {
        let player = try AVAudioPlayer(contentsOf: url)
        guard player.play() else { throw RightKitOneShotSoundError.notStarted }
        defer { player.stop() }
        let deadline = Date().addingTimeInterval(player.duration + 5)
        while player.isPlaying {
            guard Date() < deadline else { throw RightKitOneShotSoundError.stalled }
            try await Task.sleep(nanoseconds: 20_000_000)
        }
    }
}
#endif
