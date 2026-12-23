import SwiftUI

/// Lays children out left to right and wraps to a new row when the next one does not fit.
public struct RightKitFlowLayout: Layout {
    public var spacing: CGFloat
    /// Set, the layout reports the width its widest row takes and uses this when none is proposed.
    public var huggingWidth: CGFloat?

    public init(spacing: CGFloat = 8, huggingWidth: CGFloat? = nil) {
        self.spacing = spacing
        self.huggingWidth = huggingWidth
    }

    /// The origin of each item and the size of the whole, for a container `width` points wide.
    public static func arrange(sizes: [CGSize], width: CGFloat, spacing: CGFloat) -> (origins: [CGPoint], size: CGSize) {
        var origins: [CGPoint] = []
        var x: CGFloat = 0
        var y: CGFloat = 0
        var rowHeight: CGFloat = 0
        let maxWidth = max(width, 1)
        for size in sizes {
            if x > 0, x + size.width > maxWidth {
                y += rowHeight + spacing
                x = 0
                rowHeight = 0
            }
            origins.append(CGPoint(x: x, y: y))
            x += size.width + spacing
            rowHeight = max(rowHeight, size.height)
        }
        return (origins, CGSize(width: maxWidth, height: y + rowHeight))
    }

    public func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let sizes = subviews.map { $0.sizeThatFits(.unspecified) }
        let arranged = Self.arrange(sizes: sizes, width: proposal.width ?? huggingWidth ?? 0, spacing: spacing)
        guard huggingWidth != nil else { return arranged.size }
        let widest = zip(arranged.origins, sizes).map { $0.x + $1.width }.max() ?? 0
        return CGSize(width: widest, height: arranged.size.height)
    }

    public func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        let sizes = subviews.map { $0.sizeThatFits(.unspecified) }
        let origins = Self.arrange(sizes: sizes, width: bounds.width, spacing: spacing).origins
        for ((subview, size), origin) in zip(zip(subviews, sizes), origins) {
            subview.place(
                at: CGPoint(x: bounds.minX + origin.x, y: bounds.minY + origin.y),
                proposal: ProposedViewSize(size)
            )
        }
    }
}
