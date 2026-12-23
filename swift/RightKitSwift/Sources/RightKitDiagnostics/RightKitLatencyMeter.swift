import Foundation
import os

/// Keeps the latest samples of each stage of an interactive surface, marks them as signposts and logs
/// the ones over their budget.
public final class RightKitLatencyMeter<Stage: Hashable & RawRepresentable & Sendable>: @unchecked Sendable
where Stage.RawValue == String {
    public struct Summary: Equatable, Sendable {
        public let count: Int
        public let p50: Double
        public let p95: Double
        public let max: Double
    }

    private let signposter: OSSignposter
    private let log: Logger
    private let slowEvent: String
    private let budgetMs: @Sendable (Stage) -> Double
    private let onSample: @Sendable (Stage, Double) -> Void
    private let lock = NSLock()
    private var samples: [Stage: [Double]] = [:]
    private var pressStamp: UInt64 = 0
    private let keep = 512

    public init(subsystem: String, category: String,
                budgetMs: @escaping @Sendable (Stage) -> Double,
                onSample: @escaping @Sendable (Stage, Double) -> Void = { _, _ in }) {
        signposter = OSSignposter(subsystem: subsystem, category: category)
        log = Logger(subsystem: subsystem, category: category)
        slowEvent = category + ".slow"
        self.budgetMs = budgetMs
        self.onSample = onSample
    }

    public func now() -> UInt64 { DispatchTime.now().uptimeNanoseconds }

    public func milliseconds(from start: UInt64, to end: UInt64 = DispatchTime.now().uptimeNanoseconds) -> Double {
        end >= start ? Double(end - start) / 1_000_000 : 0
    }

    public func markHotkey() {
        lock.lock(); pressStamp = now(); lock.unlock()
        signposter.emitEvent("hotkey")
    }

    /// The last marked press if it is under a second old, once.
    public func takeHotkey() -> UInt64 {
        lock.lock(); defer { lock.unlock() }
        let stamp = pressStamp
        pressStamp = 0
        guard stamp != 0, milliseconds(from: stamp) < 1_000 else { return 0 }
        return stamp
    }

    public func record(_ stage: Stage, since start: UInt64, to end: UInt64 = DispatchTime.now().uptimeNanoseconds) {
        let ms = milliseconds(from: start, to: end)
        lock.lock()
        var list = samples[stage, default: []]
        list.append(ms)
        if list.count > keep { list.removeFirst(list.count - keep) }
        samples[stage] = list
        lock.unlock()
        onSample(stage, ms)
        if ms > budgetMs(stage) {
            let event = slowEvent
            log.notice("\(event, privacy: .public) stage=\(stage.rawValue, privacy: .public) ms=\(ms, format: .fixed(precision: 1))")
        }
    }

    public func beginKeystroke() -> OSSignpostIntervalState {
        signposter.beginInterval("keystroke", id: signposter.makeSignpostID())
    }

    public func endKeystroke(_ state: OSSignpostIntervalState) {
        signposter.endInterval("keystroke", state)
    }

    public func beginShow() -> OSSignpostIntervalState {
        signposter.beginInterval("show", id: signposter.makeSignpostID())
    }

    public func endShow(_ state: OSSignpostIntervalState) {
        signposter.endInterval("show", state)
    }

    public func summary(_ stage: Stage) -> Summary? {
        lock.lock()
        let list = samples[stage] ?? []
        lock.unlock()
        return Self.summarize(list)
    }

    public static func summarize(_ list: [Double]) -> Summary? {
        guard !list.isEmpty else { return nil }
        let sorted = list.sorted()
        func percentile(_ p: Double) -> Double {
            let rank = Int((Double(sorted.count) * p).rounded(.up)) - 1
            return sorted[Swift.min(sorted.count - 1, Swift.max(0, rank))]
        }
        return Summary(count: sorted.count, p50: percentile(0.5), p95: percentile(0.95), max: sorted[sorted.count - 1])
    }

    public func reset() {
        lock.lock(); samples = [:]; lock.unlock()
    }
}
