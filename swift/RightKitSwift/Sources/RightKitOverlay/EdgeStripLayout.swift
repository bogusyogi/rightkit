#if os(macOS)
import AppKit

/// The screen edge a strip hangs from.
public enum RightKitScreenEdge: Sendable {
    case top, bottom, left, right

    public var isVertical: Bool { self == .left || self == .right }

    /// The rectangle `depth` deep and `alongLength` long, `acrossStart` in from this edge. `alongStart`
    /// runs from the left, or from the top on a side edge.
    public func frame(on display: NSRect, alongStart: CGFloat, alongLength: CGFloat,
                      acrossStart: CGFloat, depth: CGFloat) -> NSRect {
        switch self {
        case .top:
            return NSRect(x: display.minX + alongStart, y: display.maxY - acrossStart - depth,
                          width: alongLength, height: depth)
        case .bottom:
            return NSRect(x: display.minX + alongStart, y: display.minY + acrossStart,
                          width: alongLength, height: depth)
        case .left:
            return NSRect(x: display.minX + acrossStart, y: display.maxY - alongStart - alongLength,
                          width: depth, height: alongLength)
        case .right:
            return NSRect(x: display.maxX - acrossStart - depth, y: display.maxY - alongStart - alongLength,
                          width: depth, height: alongLength)
        }
    }

    /// The part of `panel` that `display` shows, measured along this edge from the panel's start. The two
    /// must intersect.
    public func visibleAlongRange(of panel: NSRect, on display: NSRect) -> ClosedRange<CGFloat> {
        let visible = panel.intersection(display)
        return isVertical
            ? (panel.maxY - visible.maxY)...(panel.maxY - visible.minY)
            : (visible.minX - panel.minX)...(visible.maxX - panel.minX)
    }

    /// A position `along` this edge from `panel`'s start, measured from `display`'s start instead.
    public func alongDisplay(_ along: CGFloat, of panel: NSRect, on display: NSRect) -> CGFloat {
        isVertical ? (display.maxY - panel.maxY) + along : (panel.minX - display.minX) + along
    }
}

public struct RightKitEdgeStripMetrics: Sendable {
    /// Kept clear at both ends of the edge.
    public var margin: CGFloat
    /// The shortest room the strip is ever laid out in.
    public var minimumRoom: CGFloat
    /// Panel beyond each end of the strip, for shadows and curves.
    public var slack: CGFloat
    /// Panel beyond the strip's inner side.
    public var trail: CGFloat
    /// Gap above the usable screen for a strip with no neck.
    public var floatingGap: CGFloat

    public init(margin: CGFloat, minimumRoom: CGFloat, slack: CGFloat, trail: CGFloat, floatingGap: CGFloat) {
        self.margin = margin
        self.minimumRoom = minimumRoom
        self.slack = slack
        self.trail = trail
        self.floatingGap = floatingGap
    }
}

/// Where a strip joins the edge: `middle` along it, `inset` out from it, `neck` long.
public struct RightKitEdgeStripNeck: Sendable {
    public var middle: CGFloat?
    public var inset: CGFloat
    public var neck: CGFloat

    public init(middle: CGFloat?, inset: CGFloat, neck: CGFloat) {
        self.middle = middle
        self.inset = inset
        self.neck = neck
    }
}

/// Where a strip goes: grown from an anchor on a screen edge, or else floating at the bottom.
public struct RightKitStripDock: Equatable, Sendable {
    /// Whether it grows from the anchor, so it has a neck.
    public let attached: Bool
    public let edge: RightKitScreenEdge

    /// `anchorEdge` is nil when there is nothing to grow from.
    public init(anchorEdge: RightKitScreenEdge?) {
        attached = anchorEdge != nil
        edge = anchorEdge ?? .bottom
    }
}

/// The panel and the strip inside it. A nil neck floats the strip above the usable screen.
public struct RightKitEdgeStripLayout: Sendable {
    public let edge: RightKitScreenEdge
    public let screenFrame: NSRect
    public let panelFrame: NSRect
    public let stripRect: NSRect
    public let size: CGSize
    public let inset: CGFloat
    public let tail: CGFloat
    public let centre: CGFloat
    public let centreOnScreen: CGFloat
    public let farStart: CGFloat
    public let across: CGFloat

    public init(edge: RightKitScreenEdge, screenFrame: NSRect, visibleFrame: NSRect, neck: RightKitEdgeStripNeck?,
                across: CGFloat, metrics: RightKitEdgeStripMetrics, length: (_ room: CGFloat) -> CGFloat) {
        let vertical = edge.isVertical
        let screenLength = vertical ? screenFrame.height : screenFrame.width
        let room = max(metrics.minimumRoom, screenLength - 2 * metrics.margin)
        let length = length(room)
        let middle = neck?.middle ?? screenLength / 2
        let centreOnScreen = min(max(middle, metrics.margin + length / 2),
                                 screenLength - metrics.margin - length / 2)
        let panelLength = length + 2 * metrics.slack
        let start = centreOnScreen - panelLength / 2
        let inset = neck?.inset ?? 0
        let span = neck?.neck ?? 0
        let depth = inset + span + across + metrics.trail
        let base = neck != nil ? 0 : max(0, visibleFrame.minY - screenFrame.minY) + metrics.floatingGap
        self.edge = edge
        self.screenFrame = screenFrame
        self.panelFrame = edge.frame(on: screenFrame, alongStart: start, alongLength: panelLength,
                                     acrossStart: base, depth: depth)
        self.stripRect = edge.frame(on: screenFrame, alongStart: centreOnScreen - length / 2, alongLength: length,
                                    acrossStart: base + inset + span, depth: across)
        self.size = vertical ? CGSize(width: across, height: length) : CGSize(width: length, height: across)
        self.inset = inset
        self.tail = middle - start
        self.centre = panelLength / 2
        self.centreOnScreen = centreOnScreen
        self.farStart = base + inset + span
        self.across = across
    }

    /// A second panel of `size` hanging off the inner side of the strip.
    public func attached(size: CGSize, lead: CGFloat, neck: CGFloat, metrics: RightKitEdgeStripMetrics)
        -> (panelFrame: NSRect, inset: CGFloat, tail: CGFloat, centre: CGFloat, size: CGSize) {
        let vertical = edge.isVertical
        let across = vertical ? size.width : size.height
        let length = vertical ? size.height : size.width
        let screenLength = vertical ? screenFrame.height : screenFrame.width
        let low = metrics.margin + length / 2
        let centre = min(max(centreOnScreen, low), max(low, screenLength - metrics.margin - length / 2))
        let start = centre - (length + 2 * metrics.slack) / 2
        let depth = lead + neck + across + metrics.trail
        let frame = edge.frame(on: screenFrame, alongStart: start, alongLength: length + 2 * metrics.slack,
                               acrossStart: farStart + self.across - lead, depth: depth)
        return (frame, lead, centreOnScreen - start, (length + 2 * metrics.slack) / 2,
                vertical ? CGSize(width: across, height: length) : CGSize(width: length, height: across))
    }
}
#endif
