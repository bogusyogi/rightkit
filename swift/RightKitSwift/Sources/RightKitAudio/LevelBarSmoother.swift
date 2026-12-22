import Foundation

/// Shapes one microphone level into a row of bars with an eased rise and fall.
public enum LevelBarSmoother {
    public static let reducedMotionHeight = 0.34

    /// The next frame, or nil when no bar moved enough to redraw.
    public static func step(
        _ levels: [Double],
        level: Double,
        now: Double,
        reduceResourceUsage: Bool
    ) -> [Double]? {
        guard levels.count > 1 else { return nil }
        let base = pow(max(0, (level - 0.09) / 0.91), 0.72)
        var next = levels
        for index in next.indices {
            let previous = next[index]
            let position = Double(index) / Double(levels.count - 1)
            let envelope = 0.30 + 0.70 * pow(sin(position * .pi), 0.72)
            let flutter = !reduceResourceUsage && base > 0
                ? sin(now * (8.4 + Double(index % 5) * 0.62) + Double(index) * 1.41) * 0.22
                : 0
            let target = min(1, max(0.08, base * envelope + flutter * base))
            let rise = reduceResourceUsage ? 0.38 : 0.58
            let fall = reduceResourceUsage ? 0.16 : 0.22
            next[index] = previous + (target - previous) * (target > previous ? rise : fall)
        }
        guard zip(next, levels).contains(where: { abs($0 - $1) > 0.002 }) else { return nil }
        return next
    }

    public static func framesPerSecond(reduceMotion: Bool, reduceResourceUsage: Bool) -> Int {
        reduceMotion || reduceResourceUsage ? 15 : 60
    }
}
