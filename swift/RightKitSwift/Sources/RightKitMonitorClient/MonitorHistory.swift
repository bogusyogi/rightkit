import Foundation
import RightKitEngineClient

/// One binned slot of a history: the slot's end time and the mean of its samples, or nil for a gap.
public struct MonSlot: Sendable {
    public let time: Date
    public let value: Double?

    public init(time: Date, value: Double?) {
        self.time = time
        self.value = value
    }
}

/// Rolling system-metrics history, polled from the engine.
@MainActor
public final class MonMetricsStore {
    public static let keepMs: Double = 30 * 60 * 1000

    public private(set) var samples: [MonSample] = []

    public var latest: MonSample? { samples.last }

    public init() {}

    public func merge(_ fresh: [MonSample]) {
        let last = latest?.ts ?? 0
        let added = fresh.filter { $0.ts > last }
        if added.isEmpty { return }
        var all = samples + added
        let cutoff = (all.last?.ts ?? 0) - Self.keepMs
        all.removeAll { $0.ts < cutoff }
        samples = all
    }

    public func poll(_ engine: any EngineClient) async throws {
        let since = latest.map { Int64($0.ts) }
        let fresh = try await MonEngine.call(
            engine, "metrics_history", MonSinceParams(sinceMs: since), as: [MonSample].self, timeout: .seconds(8))
        merge(fresh)
    }

    public func lastMinutes(_ minutes: Double) -> [MonSample] {
        guard let end = latest?.ts else { return [] }
        let cutoff = end - minutes * 60_000
        return samples.filter { $0.ts >= cutoff }
    }

    public func window(minutes: Int) -> MonWindow? {
        guard samples.count >= 2, let end = latest?.ts, let first = samples.first?.ts else { return nil }
        let range = Double(minutes) * 60_000
        let short = first > end - range
        let start = short ? first : end - range
        return MonWindow(samples: samples.filter { $0.ts >= start }, start: start, end: end, short: short)
    }

    /// The number of slots `binnedSlots` returns for a span of minutes.
    public static func slotCount(minutes: Int, slotSeconds: Int = 10) -> Int {
        max(1, minutes * 60 / slotSeconds)
    }

    /// Averages `pick` over fixed slots ending at the latest sample. Empty until a sample exists.
    public func binnedSlots(minutes: Int, slotSeconds: Int = 10, pick: (MonSample) -> Double?) -> [MonSlot] {
        let slots = Self.slotCount(minutes: minutes, slotSeconds: slotSeconds)
        guard let end = latest?.ts else { return [] }
        let slotMs = Double(slotSeconds) * 1000
        let start = end - Double(slots) * slotMs
        var sums = [Double](repeating: 0, count: slots)
        var counts = [Int](repeating: 0, count: slots)
        for sample in samples where sample.ts > start {
            let index = min(max(Int((sample.ts - start - 1) / slotMs), 0), slots - 1)
            if let value = pick(sample) {
                sums[index] += value
                counts[index] += 1
            }
        }
        var out: [MonSlot] = []
        out.reserveCapacity(slots)
        for index in 0..<slots {
            let time = Date(timeIntervalSince1970: (start + Double(index + 1) * slotMs) / 1000)
            out.append(MonSlot(time: time, value: counts[index] == 0 ? nil : sums[index] / Double(counts[index])))
        }
        return out
    }
}

public struct MonWindow: Sendable {
    public let samples: [MonSample]
    public let start: Double
    public let end: Double
    public let short: Bool

    public init(samples: [MonSample], start: Double, end: Double, short: Bool) {
        self.samples = samples
        self.start = start
        self.end = end
        self.short = short
    }

    public func bins(count: Int, pick: (MonSample) -> Double?) -> [Double?] {
        let slots = max(1, count)
        let span = max(end - start, 1)
        var sums = [Double](repeating: 0, count: slots)
        var counts = [Int](repeating: 0, count: slots)
        var seen = [Bool](repeating: false, count: slots)
        for sample in samples {
            let index = min(max(Int((sample.ts - start) / span * Double(slots)), 0), slots - 1)
            seen[index] = true
            if let value = pick(sample) {
                sums[index] += value
                counts[index] += 1
            }
        }
        guard let first = seen.firstIndex(of: true), let last = seen.lastIndex(of: true) else {
            return [Double?](repeating: nil, count: slots)
        }
        var out = [Double?](repeating: nil, count: slots)
        var carry: Double?
        for index in 0..<slots {
            if counts[index] > 0 {
                let value = sums[index] / Double(counts[index])
                out[index] = value
                carry = value
            } else if seen[index] {
                carry = nil
            } else if index > first && index < last {
                out[index] = carry
            }
        }
        return out
    }
}
