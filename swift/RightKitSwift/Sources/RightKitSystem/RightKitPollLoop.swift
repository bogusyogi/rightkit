import Foundation

/// A repeating main-thread tick with at most one asynchronous pass running at a time.
@MainActor
public final class RightKitPollLoop {
    private let interval: TimeInterval
    private let tolerance: TimeInterval
    private var timer: Timer?
    public private(set) var isBusy = false

    public init(every interval: TimeInterval, tolerance: TimeInterval) {
        self.interval = interval
        self.tolerance = tolerance
    }

    public var isRunning: Bool { timer != nil }

    public func start(_ tick: @escaping @MainActor () -> Void) {
        guard timer == nil else { return }
        timer = Timer.scheduledTimer(withTimeInterval: interval, repeats: true) { _ in
            MainActor.assumeIsolated { tick() }
        }
        timer?.tolerance = tolerance
    }

    public func stop() {
        timer?.invalidate()
        timer = nil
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
