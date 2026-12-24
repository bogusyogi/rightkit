import SwiftUI

/// A horizontal progress bar: a track `RoundedRectangle` and a fill `RoundedRectangle` whose width
/// follows the fraction. A bar, not a ring (ProgressView and `Circle().trim` are not covered by SwiftRight).
public struct HubProgressBar: View {
    private let fraction: Double
    private let tone: HubTone
    private let height: CGFloat
    @Environment(\.hubTheme) private var theme
    @Environment(\.colorScheme) private var scheme

    /// - Parameters:
    ///   - value: Progress from 0 to 1; values outside are clamped.
    ///   - tone: The fill colour.
    ///   - height: Bar thickness in points.
    public init(value: Double, tone: HubTone = .accent, height: CGFloat = 6) {
        self.fraction = value.isFinite ? min(1, max(0, value)) : 0
        self.tone = tone
        self.height = height
    }

    private var palette: HubPalette { theme.palette(scheme) }

    public var body: some View {
        HubFractionLayout(fraction: fraction) {
            RoundedRectangle(cornerRadius: theme.radii.pill).fill(palette.fill3.color)
            RoundedRectangle(cornerRadius: theme.radii.pill).fill(tone.color(in: palette).color)
        }
        .frame(height: height)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Progress")
        .accessibilityValue("\(Int((fraction * 100).rounded())) percent")
    }
}

/// Places the first subview over the full bounds and the second over the leading `fraction` of the
/// width, so the fill's width is set by layout and no clip or trim is needed.
public struct HubFractionLayout: Layout {
    private let fraction: Double

    /// `fraction` runs from 0 to 1; values outside are clamped.
    public init(fraction: Double) {
        self.fraction = fraction.isFinite ? min(1, max(0, fraction)) : 0
    }

    public func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        CGSize(width: proposal.width ?? 100, height: proposal.height ?? 6)
    }

    public func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        guard subviews.count >= 2 else { return }
        subviews[0].place(
            at: bounds.origin,
            anchor: .topLeading,
            proposal: ProposedViewSize(width: bounds.width, height: bounds.height)
        )
        subviews[1].place(
            at: bounds.origin,
            anchor: .topLeading,
            proposal: ProposedViewSize(width: bounds.width * fraction, height: bounds.height)
        )
    }
}

/// Splits the width between the subviews by weight, from the leading edge, with a one-point gap after each.
public struct HubWeightedLayout: Layout {
    private let weights: [Double]

    public init(weights: [Double]) {
        self.weights = weights
    }

    public func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        CGSize(width: proposal.width ?? 200, height: proposal.height ?? 22)
    }

    public func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        let total = weights.reduce(0, +)
        guard total > 0 else { return }
        var x = bounds.minX
        for (index, subview) in subviews.enumerated() where index < weights.count {
            let width = bounds.width * weights[index] / total
            subview.place(
                at: CGPoint(x: x, y: bounds.minY),
                anchor: .topLeading,
                proposal: ProposedViewSize(width: max(width - 1, 0.5), height: bounds.height)
            )
            x += width
        }
    }
}
