import SwiftUI

/// Places its children in one row, vertically centred, with the same gap before, between and after
/// them.
public struct RightKitEqualGapLayout: Layout {
    public init() {}

    public static func gap(containerWidth: CGFloat, itemWidths: [CGFloat]) -> CGFloat {
        max(0, (containerWidth - itemWidths.reduce(0, +)) / CGFloat(itemWidths.count + 1))
    }

    public func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let sizes = subviews.map { $0.sizeThatFits(.unspecified) }
        return CGSize(
            width: proposal.width ?? sizes.reduce(0) { $0 + $1.width },
            height: proposal.height ?? sizes.map(\.height).max() ?? 0
        )
    }

    public func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        let sizes = subviews.map { $0.sizeThatFits(.unspecified) }
        let gap = Self.gap(containerWidth: bounds.width, itemWidths: sizes.map(\.width))
        var x = bounds.minX + gap
        for (subview, size) in zip(subviews, sizes) {
            subview.place(at: CGPoint(x: x, y: bounds.midY), anchor: .leading, proposal: ProposedViewSize(size))
            x += size.width + gap
        }
    }
}
