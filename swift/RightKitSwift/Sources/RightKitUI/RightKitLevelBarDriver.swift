#if os(iOS)
import Combine
import QuartzCore
#endif

/// The level-bar buffer a display link drives. Each method returns the next bars, or nil when
/// nothing changes.
public struct RightKitLevelBarBuffer: Equatable, Sendable {
    public private(set) var bars: [Double]
    public let reducedMotionHeight: Double

    public init(count: Int, reducedMotionHeight: Double) {
        self.bars = [Double](repeating: 0, count: max(0, count))
        self.reducedMotionHeight = reducedMotionHeight
    }

    /// True when a bar was not already at zero.
    @discardableResult
    public mutating func clear() -> Bool {
        guard bars.contains(where: { $0 != 0 }) else { return false }
        bars = bars.map { _ in 0 }
        return true
    }

    public mutating func flatten() {
        bars = bars.map { _ in reducedMotionHeight }
    }

    /// True when the bars changed. Under reduce motion `step` is not asked.
    public mutating func advance(reduceMotion: Bool, step: ([Double]) -> [Double]?) -> Bool {
        if reduceMotion {
            guard bars.contains(where: { $0 != reducedMotionHeight }) else { return false }
            flatten()
            return true
        }
        guard let next = step(bars) else { return false }
        bars = next
        return true
    }
}

#if os(iOS)
/// Publishes level bars once per display frame. The motion itself (`step`) and the frame rate are
/// supplied by the host. Call `stop()` when the bars leave the screen: the link holds the driver.
@MainActor
public final class RightKitLevelBarDriver: ObservableObject {
    public var barLevels: [Double] { buffer.bars }
    private var buffer: RightKitLevelBarBuffer
    private let framesPerSecond: (_ reduceMotion: Bool, _ reduceResourceUsage: Bool) -> Int
    private let step: (_ bars: [Double], _ level: Double, _ now: CFTimeInterval, _ reduceResourceUsage: Bool) -> [Double]?
    private var link: CADisplayLink?
    private var level: () -> Double = { 0 }
    private var reduceMotion = false
    private var reduceResourceUsage = false

    public init(
        count: Int,
        reducedMotionHeight: Double,
        framesPerSecond: @escaping (Bool, Bool) -> Int,
        step: @escaping ([Double], Double, CFTimeInterval, Bool) -> [Double]?
    ) {
        self.buffer = RightKitLevelBarBuffer(count: count, reducedMotionHeight: reducedMotionHeight)
        self.framesPerSecond = framesPerSecond
        self.step = step
    }

    public func start(reduceMotion: Bool, reduceResourceUsage: Bool = false, level: @escaping () -> Double) {
        self.level = level
        self.reduceMotion = reduceMotion
        self.reduceResourceUsage = reduceResourceUsage
        guard link == nil else { return }
        let link = CADisplayLink(target: self, selector: #selector(tick))
        link.preferredFramesPerSecond = framesPerSecond(reduceMotion, reduceResourceUsage)
        link.add(to: .main, forMode: .common)
        self.link = link
    }

    public func stop() {
        link?.invalidate()
        link = nil
        var next = buffer
        guard next.clear() else { return }
        publish(next)
    }

    public func setReduceMotion(_ enabled: Bool) {
        reduceMotion = enabled
        link?.preferredFramesPerSecond = framesPerSecond(enabled, reduceResourceUsage)
        if enabled {
            var next = buffer
            next.flatten()
            publish(next)
        }
    }

    public func setReduceResourceUsage(_ enabled: Bool) {
        reduceResourceUsage = enabled
        link?.preferredFramesPerSecond = framesPerSecond(reduceMotion, enabled)
    }

    private func publish(_ next: RightKitLevelBarBuffer) {
        objectWillChange.send()
        buffer = next
    }

    @objc private func tick() {
        var next = buffer
        let changed = next.advance(reduceMotion: reduceMotion) {
            step($0, level(), CACurrentMediaTime(), reduceResourceUsage)
        }
        if changed { publish(next) }
    }
}
#endif
