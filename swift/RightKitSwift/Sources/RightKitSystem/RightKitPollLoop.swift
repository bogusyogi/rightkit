import Foundation

/// A repeating main-thread tick with at most one asynchronous pass running at a time.
@MainActor
public final class RightKitPollLoop {
    private var interval: TimeInterval
    private var tolerance: TimeInterval
    private let mode: RunLoop.Mode
    private var timer: Timer?
    private var tick: (@MainActor () -> Void)?
    public private(set) var isBusy = false

    /// `mode` is `.common` for a loop that must also tick while a menu or a drag tracks.
    public init(every interval: TimeInterval, tolerance: TimeInterval, mode: RunLoop.Mode = .default) {
        self.interval = interval
        self.tolerance = tolerance
        self.mode = mode
    }

    public var isRunning: Bool { timer != nil }

    public func start(_ tick: @escaping @MainActor () -> Void) {
        guard timer == nil else { return }
        self.tick = tick
        let timer = Timer(timeInterval: interval, repeats: true) { _ in
            MainActor.assumeIsolated { tick() }
        }
        timer.tolerance = tolerance
        RunLoop.main.add(timer, forMode: mode)
        self.timer = timer
    }

    public func stop() {
        timer?.invalidate()
        timer = nil
        tick = nil
    }

    /// Changes the beat. A running loop starts its wait anew; the same interval changes nothing.
    public func setInterval(_ seconds: TimeInterval, tolerance: TimeInterval) {
        guard seconds != interval else { return }
        interval = seconds
        self.tolerance = tolerance
        guard let tick, timer != nil else { return }
        timer?.invalidate()
        timer = nil
        start(tick)
    }

    /// Runs `work` unless the previous pass has not finished.
    public func run(_ work: @escaping @MainActor () async -> Void) {
        guard !isBusy else { return }
        isBusy = true
        Task {
            await work()
            self.isBusy = false
        }
    }
}
