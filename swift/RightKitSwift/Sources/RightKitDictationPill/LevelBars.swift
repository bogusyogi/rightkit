#if os(macOS)
import SwiftUI

/// A row of capsule bars driven by levels 0...1. Colour and every dimension are the host's.
public struct RightKitPillLevelBars: View {
    private let levels: [Double]
    private let barWidth, spacing, minimumHeight, heightTravel: CGFloat
    private let size: CGSize
    private let color: Color
    private let accessibilityLabel: String?

    /// Each bar is `minimumHeight + level * heightTravel` tall. With no `accessibilityLabel` the
    /// row is hidden from accessibility.
    public init(
        levels: [Double], barWidth: CGFloat, spacing: CGFloat, minimumHeight: CGFloat,
        heightTravel: CGFloat, size: CGSize, color: Color, accessibilityLabel: String? = nil
    ) {
        self.levels = levels
        self.barWidth = barWidth
        self.spacing = spacing
        self.minimumHeight = minimumHeight
        self.heightTravel = heightTravel
        self.size = size
        self.color = color
        self.accessibilityLabel = accessibilityLabel
    }

    public static func height(level: Double, minimum: CGFloat, travel: CGFloat) -> CGFloat {
        max(minimum, minimum + CGFloat(min(1, max(0, level))) * travel)
    }

    /// The middle `count` values of `levels`, or all of them when there are fewer.
    public static func centered(_ levels: [Double], count: Int) -> [Double] {
        let start = max(0, (levels.count - count) / 2)
        return Array(levels.dropFirst(start).prefix(max(0, count)))
    }

    public var body: some View {
        let row = HStack(spacing: spacing) {
            ForEach(Array(levels.enumerated()), id: \.offset) { _, level in
                Capsule()
                    .fill(color)
                    .frame(width: barWidth, height: Self.height(level: level, minimum: minimumHeight, travel: heightTravel))
            }
        }
        .frame(width: size.width, height: size.height)
        if let accessibilityLabel {
            row.accessibilityLabel(accessibilityLabel)
        } else {
            row.accessibilityHidden(true)
        }
    }
}
#endif
