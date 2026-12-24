#if os(macOS)
import Foundation

/// A host's sensor pass: what is read is published only while somebody wants the detail, and an
/// occasional count runs no more often than its interval.
public struct RightKitPublishingSampler {
    private var sampler: RightKitSystemSampler
    private let latest: RightKitLatestReading
    private let interval: TimeInterval
    private let occasional: (Date) -> Void
    private var due = RightKitTimedValue<Void>()

    public init(
        sampler: RightKitSystemSampler, latest: RightKitLatestReading, interval: TimeInterval = 900,
        occasional: @escaping (Date) -> Void
    ) {
        self.sampler = sampler
        self.latest = latest
        self.interval = interval
        self.occasional = occasional
    }

    public mutating func sample(now: Date = Date(), detail: Bool = true) -> RightKitSystemSampler.Reading {
        let occasional = occasional
        due.value(lifetime: interval, now: now) { occasional(now) }
        let reading = sampler.sample(now: now, detail: detail)
        latest.publish(detail ? reading.published : [:])
        return reading
    }
}
#endif
