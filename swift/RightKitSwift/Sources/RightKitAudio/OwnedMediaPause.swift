import Foundation
#if os(iOS)
import AVFoundation
import MediaPlayer
#endif

public enum OwnedMediaState: String, Sendable {
    case stopped, playing, paused, interrupted, seekingForward, seekingBackward, unknown
}

@MainActor
public protocol OwnedMediaPlayer {
    var mediaState: OwnedMediaState { get }
    var otherAudioPlaying: Bool { get }
    func pauseMedia()
    func resumeMedia()
}

/// Pauses a media player for a session and resumes only what this owner paused.
@MainActor
public final class OwnedMediaPause {
    private var ownedSessionID: String?
    private let playerName: String
    private let player: () -> OwnedMediaPlayer
    private let record: (_ event: String, _ fields: [String: Any]) -> Void

    public init(
        playerName: String,
        player: @escaping () -> OwnedMediaPlayer,
        record: @escaping (_ event: String, _ fields: [String: Any]) -> Void
    ) {
        self.playerName = playerName
        self.player = player
        self.record = record
    }

    public func pauseIfPlaying(sessionID: String, source: String) {
        let player = player()
        let state = player.mediaState
        record("media_owner_pause_decision", [
            "session_id": sessionID,
            "source": source,
            "player": playerName,
            "state": state.rawValue,
            "other_audio_playing": player.otherAudioPlaying,
        ])
        guard state == .playing else { return }
        player.pauseMedia()
        ownedSessionID = sessionID
        record("media_owner_paused", [
            "session_id": sessionID,
            "player": playerName,
            "state_after": player.mediaState.rawValue,
        ])
    }

    public func resumeIfOwned(reason: String) {
        guard let owner = ownedSessionID else { return }
        ownedSessionID = nil
        let player = player()
        let state = player.mediaState
        guard state == .paused else {
            record("media_owner_resume_skipped", [
                "session_id": owner,
                "reason": reason,
                "player": playerName,
                "state": state.rawValue,
            ])
            return
        }
        player.resumeMedia()
        record("media_owner_resumed", [
            "session_id": owner,
            "reason": reason,
            "player": playerName,
            "state_after": player.mediaState.rawValue,
        ])
    }
}

#if os(iOS)
/// The system Music app as an ``OwnedMediaPlayer``.
@MainActor
public struct SystemMusicOwnedPlayer: OwnedMediaPlayer {
    public init() {}

    private var player: MPMusicPlayerController { .systemMusicPlayer }

    public var mediaState: OwnedMediaState {
        switch player.playbackState {
        case .stopped: return .stopped
        case .playing: return .playing
        case .paused: return .paused
        case .interrupted: return .interrupted
        case .seekingForward: return .seekingForward
        case .seekingBackward: return .seekingBackward
        @unknown default: return .unknown
        }
    }

    public var otherAudioPlaying: Bool { AVAudioSession.sharedInstance().isOtherAudioPlaying }
    public func pauseMedia() { player.pause() }
    public func resumeMedia() { player.play() }
}
#endif
