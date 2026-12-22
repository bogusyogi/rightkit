import Foundation

/// Warm-up & exponential smoothing for a displayed microphone level.
@MainActor
public final class MicrophoneLevelMeter {
    private let warmupTicks: Int
    private let smoothing: Double
    private let intervalNanoseconds: UInt64
    private var warmupRemaining = 0
    private var lastSmoothed: Double = 0
    private var task: Task<Void, Never>?

    public init(warmupTicks: Int = 4, smoothing: Double = 0.55, intervalNanoseconds: UInt64 = 80_000_000) {
        self.warmupTicks = warmupTicks
        self.smoothing = smoothing
        self.intervalNanoseconds = intervalNanoseconds
    }

    /// Polls until `stop()` or until `source` returns nil. `publish` runs only for a visible change.
    public func start(source: @escaping @MainActor () -> Double?,
                      current: @escaping @MainActor () -> Double,
                      publish: @escaping @MainActor (Double) -> Void) {
        stop()
        warmupRemaining = warmupTicks
        let interval = intervalNanoseconds
        task = Task { @MainActor [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(nanoseconds: interval)
                guard !Task.isCancelled else { return }
                guard let self, let raw = source() else { return }
                if let level = self.step(raw: raw, current: current()) { publish(level) }
            }
        }
    }

    public func stop() {
        task?.cancel()
        task = nil
        warmupRemaining = 0
        lastSmoothed = 0
    }

    /// The level to show, or nil when it has not moved enough.
    public func step(raw: Double, current: Double) -> Double? {
        let smoothed: Double
        if warmupRemaining > 0 {
            warmupRemaining -= 1
            smoothed = 0
        } else {
            smoothed = (raw * smoothing) + (lastSmoothed * (1 - smoothing))
        }
        lastSmoothed = smoothed
        if abs(smoothed - current) >= 0.01 || (smoothed == 0 && current != 0) { return smoothed }
        return nil
    }
}
