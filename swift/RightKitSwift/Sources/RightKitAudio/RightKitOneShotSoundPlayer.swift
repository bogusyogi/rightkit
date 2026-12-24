import Foundation
#if os(macOS)
import AppKit
#endif
@preconcurrency import AVFoundation

public final class RightKitOneShotSoundPlayer {
    private let log: (@Sendable (String) -> Void)?
    private var player: AVAudioPlayer?

    public init(log: (@Sendable (String) -> Void)?) {
        self.log = log
    }

    /// Whether a line given to `log` reports a file that could not be played.
    public static func isFailure(_ outcome: String) -> Bool {
        outcome.hasPrefix("outcome=error")
    }

    @discardableResult
    public func play(fileAt url: URL) -> Bool {
        do {
            let player = try AVAudioPlayer(contentsOf: url)
            player.prepareToPlay()
            self.player = player
            let started = player.play()
            log?("outcome=\(started ? "started" : "rejected")")
            return started
        } catch {
            log?("outcome=error detail=\(error.localizedDescription)")
            #if os(macOS)
            return NSSound(contentsOf: url, byReference: true)?.play() ?? false
            #else
            return false
            #endif
        }
    }
}
