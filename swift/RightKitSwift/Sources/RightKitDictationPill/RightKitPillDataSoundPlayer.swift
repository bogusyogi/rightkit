#if os(macOS)
import AVFoundation
import Foundation

/// Plays one in-memory sound (WAV or any `AVAudioPlayer` format) on a private serial queue, so the
/// caller never waits on decoding or device start. Each `play()` builds a fresh player, starts it, and
/// keeps it until the next call so playback is not cut short. `log` receives `outcome=started`,
/// `outcome=rejected` (the player declined to start) or `outcome=error` (the data did not decode).
public final class RightKitPillDataSoundPlayer: @unchecked Sendable {
    private let queue: DispatchQueue
    private let makeData: @Sendable () -> Data
    private var data: Data?  // queue-confined
    private let log: (@Sendable (String) -> Void)?
    private var player: AVAudioPlayer?

    /// `queueLabel` names the serial queue (the host picks it).
    public convenience init(queueLabel: String, data: Data, log: (@Sendable (String) -> Void)?) {
        self.init(queueLabel: queueLabel, makeData: { data }, log: log)
    }

    /// `makeData` runs once, on the private queue, at the first `play()` (for synthesized sounds).
    public init(queueLabel: String, makeData: @escaping @Sendable () -> Data, log: (@Sendable (String) -> Void)?) {
        self.queue = DispatchQueue(label: queueLabel, qos: .userInitiated)
        self.makeData = makeData
        self.log = log
    }

    /// Plays a synthesized tone. `log` also receives the tone's length, except when it did not decode.
    public convenience init(queueLabel: String, tone: RightKitPillSweepTone, log: @escaping @Sendable (String) -> Void) {
        let milliseconds = Int((tone.duration * 1_000).rounded())
        self.init(queueLabel: queueLabel, makeData: { tone.wavData() }, log: { outcome in
            log(outcome == "outcome=error" ? outcome : "\(outcome) duration_ms=\(milliseconds)")
        })
    }

    public func play() {
        queue.async { [weak self] in
            self?.playOnQueue()
        }
    }

    private func playOnQueue() {
        let data = self.data ?? makeData()
        self.data = data
        do {
            let player = try AVAudioPlayer(data: data)
            player.prepareToPlay()
            let started = player.play()
            self.player = player
            log?("outcome=\(started ? "started" : "rejected")")
        } catch {
            log?("outcome=error")
        }
    }
}
#endif
