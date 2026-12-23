import CoreGraphics

/// The gap that is the same before, between and after a row of items. The row's layout is the host's.
public enum RightKitEqualGap {
    public static func gap(containerWidth: CGFloat, itemWidths: [CGFloat]) -> CGFloat {
        max(0, (containerWidth - itemWidths.reduce(0, +)) / CGFloat(itemWidths.count + 1))
    }
}
