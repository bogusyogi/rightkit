import Foundation

/// Reports a capture whose retained sample count has stopped growing.
public struct CaptureStallDetector: Sendable {
    private let timeout: TimeInterval
    private var lastSampleCount = 0
    private var lastGrowthAt: Date = .distantPast

    public init(timeout: TimeInterval) { self.timeout = timeout }

    public mutating func reset() {
        lastSampleCount = 0
        lastGrowthAt = .distantPast
    }

    /// The stalled duration once it reaches the timeout; the clock then restarts.
    public mutating func observe(sampleCount: Int, now: Date = Date()) -> TimeInterval? {
        if sampleCount > lastSampleCount {
            lastSampleCount = sampleCount
            lastGrowthAt = now
            return nil
        }
        guard lastGrowthAt != .distantPast else {
            lastGrowthAt = now
            return nil
        }
        let stalled = now.timeIntervalSince(lastGrowthAt)
        guard stalled >= timeout else { return nil }
        lastGrowthAt = now
        return stalled
    }
}
