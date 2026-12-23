import CoreGraphics

/// The rules under a row of level bars driven by levels 0...1; the bars themselves are the host's.
public enum RightKitPillLevelBars {
    public static func height(level: Double, minimum: CGFloat, travel: CGFloat) -> CGFloat {
        max(minimum, minimum + CGFloat(min(1, max(0, level))) * travel)
    }

    /// The middle `count` values of `levels`, or all of them when there are fewer.
    public static func centered(_ levels: [Double], count: Int) -> [Double] {
        let start = max(0, (levels.count - count) / 2)
        return Array(levels.dropFirst(start).prefix(max(0, count)))
    }
}
