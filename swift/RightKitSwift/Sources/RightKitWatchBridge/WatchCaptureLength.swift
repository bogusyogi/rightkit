import AVFoundation
import Foundation

/// How long a stopped recording is. `AVAudioRecorder.currentTime` is 0 once the recorder has stopped by
/// itself, at the duration cap or in an interruption, so it cannot tell a full recording from an empty one.
struct WatchCaptureLength: Equatable {
    /// Seconds of sound in the file; nil when it cannot be read.
    let file: TimeInterval?
    /// Seconds since recording started.
    let clock: TimeInterval

    init(file: TimeInterval?, clock: TimeInterval) {
        self.file = file
        self.clock = max(0, clock)
    }

    /// Too short only when the file and the clock both say so: a file that may hold sound is kept.
    func isTooShort(minimum: TimeInterval) -> Bool {
        max(file ?? 0, clock) < minimum
    }

    /// The length to report. The phone refuses a recording longer than the cap, and a full one can run a
    /// few milliseconds over it.
    func reported(maximum: TimeInterval) -> TimeInterval {
        let seconds = file.flatMap { $0 > 0 ? $0 : nil } ?? clock
        return min(seconds, maximum)
    }

    static func seconds(in url: URL) -> TimeInterval? {
        guard let audio = try? AVAudioFile(forReading: url), audio.processingFormat.sampleRate > 0 else { return nil }
        return Double(audio.length) / audio.processingFormat.sampleRate
    }
}
