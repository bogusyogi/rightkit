#if os(macOS)
import AppKit

/// A hole the display hardware cuts into the top edge of a screen.
public struct RightKitHardwareNotch: Equatable, Sendable {
    public let width: CGFloat
    public let height: CGFloat

    public init(width: CGFloat, height: CGFloat) {
        self.width = width
        self.height = height
    }

    /// From the width of the display, the two areas beside the hole and the safe area's top: the hole
    /// is as wide as the areas leave and as tall as the tallest of the three. Nil when they leave none.
    public init?(displayWidth: CGFloat, left: CGSize, right: CGSize, safeAreaTop: CGFloat) {
        let width = displayWidth - left.width - right.width
        let height = max(safeAreaTop, max(left.height, right.height))
        guard width > 0, height > 0 else { return nil }
        self.init(width: width, height: height)
    }

    /// The hole is in the top edge, so a bar on any other edge has no cutout.
    public func counting(on edge: RightKitScreenEdge) -> RightKitHardwareNotch? {
        edge == .top ? self : nil
    }
}

/// How a bar on the top edge stands against the hardware cutout.
public struct RightKitCutoutProximity: Equatable, Sendable {
    public var depth: CGFloat
    /// How far the bar's end reaches into the cutout.
    public var overlap: CGFloat
    /// The bar's trailing end is the one at the cutout.
    public var atTrailingEnd: Bool
    public var width: CGFloat
    public var joined: Bool

    public init(depth: CGFloat, overlap: CGFloat, atTrailingEnd: Bool = false, width: CGFloat = 0,
                joined: Bool = true) {
        self.depth = depth
        self.overlap = overlap
        self.atTrailingEnd = atTrailingEnd
        self.width = width
        self.joined = joined
    }

    /// A joined bar that ends at the cutout is carried on the cutout's leading side.
    public var carriedOnLeadingSide: Bool { joined && atTrailingEnd }

    /// The length a joined bar buries in the cutout, in the bar's own unscaled measure.
    public func bleed(scale: CGFloat) -> CGFloat {
        joined ? max(0, overlap) / max(scale, 0.0001) : 0
    }

    /// The scale at which a joined bar `contentDepth` deep is as deep as the cutout and its bezel.
    public func mergedScale(contentDepth: CGFloat, bezel: CGFloat) -> CGFloat? {
        guard joined, contentDepth > 0 else { return nil }
        return (depth + bezel) / contentDepth
    }

    /// A change of proximity is animated only once the bar has settled, and only when a bar that stays
    /// near the cutout joins or leaves it.
    public static func animatesChange(from old: RightKitCutoutProximity?, to new: RightKitCutoutProximity?,
                                      settled: Bool) -> Bool {
        guard settled, let old, let new else { return false }
        return old.joined != new.joined
    }

    /// Whether a bar's reading runs across the cutout: readings are shown and a bar of one cell is joined.
    public static func readsAcross(_ cutout: RightKitCutoutProximity?, showsReadings: Bool, cellCount: Int) -> Bool {
        showsReadings && cutout?.joined == true && cellCount == 1
    }

    /// The depth a bar is drawn at: `merged` while it is joined to the cutout, else `expanded` or `resting`.
    public static func barDepth(_ cutout: RightKitCutoutProximity?, isExpanded: Bool, resting: CGFloat,
                                expanded: CGFloat, merged: CGFloat) -> CGFloat {
        if cutout?.joined == true { return merged }
        return isExpanded ? expanded : resting
    }
}

/// One drawn piece of a bar, measured along its edge from the panel's start.
public struct RightKitCutoutWing: Identifiable, Equatable, Sendable {
    public var id: Int
    public var lead: CGFloat
    public var onTheLeft: Bool
    public var carriesCells: Bool
    public var length: CGFloat
    public var depth: CGFloat

    public init(id: Int, lead: CGFloat, onTheLeft: Bool, carriesCells: Bool, length: CGFloat, depth: CGFloat) {
        self.id = id
        self.lead = lead
        self.onTheLeft = onTheLeft
        self.carriesCells = carriesCells
        self.length = length
        self.depth = depth
    }

    public var middle: CGFloat { lead + length / 2 }

    /// The one piece of a bar with no cutout to go around: `length` of a bar that is `full` long, centred.
    public static func alone(slack: CGFloat, full: CGFloat, length: CGFloat, depth: CGFloat) -> RightKitCutoutWing {
        RightKitCutoutWing(id: 0, lead: slack + (full - length) / 2, onTheLeft: false, carriesCells: true,
                           length: length, depth: depth)
    }

    /// `along` as a distance into this piece in the bar's unscaled measure; nil outside the piece.
    public func offset(of along: CGFloat, scale: CGFloat) -> CGFloat? {
        guard along >= lead - 0.001, along <= lead + length + 0.001 else { return nil }
        return (along - lead) / max(scale, 0.0001)
    }

    /// Where something hangs from: the cell at unscaled `centre`, else the piece's middle.
    public func anchor(cell centre: CGFloat?, scale: CGFloat) -> CGFloat {
        centre.map { lead + $0 * scale } ?? middle
    }
}

/// Where the cutout's walls fall against a bar.
public struct RightKitCutoutSpanRelation: Equatable, Sendable {
    /// The near wall, measured from the bar's lead.
    public let from: CGFloat
    /// The far wall, measured from the bar's lead.
    public let to: CGFloat
    public let overlaps: Bool
    public let easesBefore: Bool
    public let easesAfter: Bool
    public let nearEndInside: Bool
    public let farEndInside: Bool

    public init(holeMiddle: CGFloat, holeWidth: CGFloat, barLead: CGFloat, barLength: CGFloat) {
        let left = holeMiddle - holeWidth / 2, right = holeMiddle + holeWidth / 2
        let near = barLead, far = barLead + barLength
        let e: CGFloat = 0.5
        let over = far > left - e && near < right + e
        from = left - near
        to = right - near
        overlaps = over
        easesBefore = near < left - e && far > left - e || !over && far <= left
        easesAfter = near < right + e && far > right + e || !over && near >= right
        nearEndInside = near > left + e && near < right - e
        farEndInside = far > left + e && far < right - e
    }
}

/// The strand that joins a bar to the cutout it has been drawn away from.
public struct RightKitCutoutNeck: Equatable, Sendable {
    public var wall: CGFloat
    public var tip: CGFloat
    /// 1 when the bar is on the far side of the cutout, -1 on the near side.
    public var side: CGFloat
    /// 0 touching, 1 at the end of the stretch.
    public var apart: CGFloat
}

/// The rules of a bar on the top edge beside a hardware cutout. Offsets are the bar's distance from
/// standing against the cutout's trailing wall. A host conforms a type to it and overrides the
/// distances it wants different.
public protocol RightKitCutoutGeometry {
    /// How far a joined bar's end sits inside the cutout.
    static var cutoutOverlap: CGFloat { get }
    /// How far past that the bar may be pushed before it swaps ends.
    static var cutoutTravel: CGFloat { get }
    /// The reach of the magnetic pull around a resting place.
    static var cutoutCapture: CGFloat { get }
    static var cutoutGrip: CGFloat { get }
    /// The longest gap a neck stretches across.
    static var cutoutStretch: CGFloat { get }
}

extension RightKitCutoutGeometry {
    public static var cutoutOverlap: CGFloat { 12 }
    public static var cutoutTravel: CGFloat { 24 }
    public static var cutoutCapture: CGFloat { 48 }
    public static var cutoutGrip: CGFloat { 0.15 }
    public static var cutoutStretch: CGFloat { 48 }

    public static var cutoutDeepest: CGFloat { cutoutOverlap + cutoutTravel }

    public static func cutoutStanding(alongOffset: CGFloat) -> (atTrailingEnd: Bool, overlap: CGFloat) {
        let flip = cutoutOverlap - cutoutDeepest
        guard alongOffset < flip else {
            return (atTrailingEnd: false, overlap: cutoutOverlap - alongOffset)
        }
        return (atTrailingEnd: true, overlap: cutoutDeepest + alongOffset - flip)
    }

    /// Whether a bar held off the cutout is near enough to feel it.
    public static func cutoutFreelyNear(alongOffset a: CGFloat, width: CGFloat, bar: CGFloat) -> Bool {
        let reach = 2 * cutoutDeepest
        return a >= cutoutOverlap - width - bar - reach && a <= cutoutOverlap + reach
    }

    public static func magnetised(_ a: CGFloat, width: CGFloat, bar: CGFloat) -> CGFloat {
        for target in [0, 2 * cutoutOverlap - width - bar] {
            let d = a - target
            guard abs(d) < cutoutCapture else { continue }
            let rest = 1 - abs(d) / cutoutCapture
            return target + d * (1 - (1 - cutoutGrip) * rest * rest)
        }
        return a
    }

    public static func freeOffset(fromStanding a: CGFloat, width: CGFloat, bar: CGFloat) -> CGFloat {
        let stand = cutoutStanding(alongOffset: a)
        guard stand.atTrailingEnd else { return a }
        return cutoutOverlap - width + stand.overlap - bar
    }

    public static func standingOffset(fromFree a: CGFloat, width: CGFloat, bar: CGFloat) -> CGFloat {
        let flip = cutoutOverlap - cutoutDeepest
        let lead = width / 2 - cutoutOverlap + a
        guard lead + bar / 2 < 0 else { return max(a, flip) }
        let overlap = lead + bar + width / 2
        return min(overlap - cutoutDeepest + flip, flip - 0.5)
    }

    /// The offset a bar released near the cutout goes to; nil when it is not near.
    public static func cutoutLanding(alongOffset a: CGFloat, width: CGFloat, bar: CGFloat) -> CGFloat? {
        guard cutoutFreelyNear(alongOffset: a, width: width, bar: bar) else { return nil }
        let lead = width / 2 - cutoutOverlap + a
        return lead + bar / 2 >= 0 ? 0 : 2 * (cutoutOverlap - cutoutDeepest)
    }

    /// Proximity of a bar on `edge` to `notch`, which only the top edge has. With `heldBar`, the length
    /// of a bar kept off the cutout, it is never joined.
    public static func cutoutProximity(_ notch: RightKitHardwareNotch?, edge: RightKitScreenEdge,
                                       alongOffset: CGFloat,
                                       heldBar: CGFloat? = nil) -> RightKitCutoutProximity? {
        guard let notch = notch?.counting(on: edge) else { return nil }
        if let bar = heldBar {
            guard cutoutFreelyNear(alongOffset: alongOffset, width: notch.width, bar: bar) else { return nil }
            return RightKitCutoutProximity(depth: notch.height, overlap: cutoutOverlap - alongOffset,
                                           atTrailingEnd: false, width: notch.width, joined: false)
        }
        let (atTrailingEnd, overlap) = cutoutStanding(alongOffset: alongOffset)

        guard overlap >= cutoutOverlap - cutoutTravel,
              overlap <= cutoutDeepest + cutoutTravel else { return nil }

        let joined = overlap >= cutoutOverlap && overlap <= cutoutDeepest
        return RightKitCutoutProximity(depth: notch.height, overlap: overlap,
                                       atTrailingEnd: atTrailingEnd, width: notch.width, joined: joined)
    }

    /// Where a panel of `panelSize` goes on `edge` of the screen, clamped so the bar stays on it and,
    /// on a top edge with a cutout, steered around the cutout. `slack` is the panel beyond each end of
    /// the bar; the extents are what hangs past the bar's ends.
    public static func panelFrame(
        on full: CGRect,
        hardwareNotch: RightKitHardwareNotch?,
        panelSize: CGSize,
        edge: RightKitScreenEdge,
        alongOffset: CGFloat = 0,
        slack: CGFloat = 0,
        trailingExtent: CGFloat = 0,
        leadingExtent: CGFloat = 0,
        heldBar: CGFloat? = nil
    ) -> CGRect {
        let width = panelSize.width.rounded(.up)
        let height = panelSize.height.rounded(.up)

        func clamp(_ value: CGFloat, min lo: CGFloat, max hi: CGFloat) -> CGFloat {
            guard lo <= hi else { return lo }
            return Swift.min(Swift.max(value, lo), hi)
        }

        let origin: CGPoint
        switch edge {
        case .right:
            let y = clamp(full.midY - height / 2 - alongOffset,
                          min: full.minY - slack + trailingExtent,
                          max: full.maxY - height + slack - leadingExtent)
            origin = CGPoint(x: full.maxX - width, y: y)
        case .left:
            let y = clamp(full.midY - height / 2 - alongOffset,
                          min: full.minY - slack + trailingExtent,
                          max: full.maxY - height + slack - leadingExtent)
            origin = CGPoint(x: full.minX, y: y)
        case .top:
            var wanted: CGFloat = full.midX - width / 2 + alongOffset
            if let bar = heldBar, let cutout = hardwareNotch {
                wanted = cutoutFreelyNear(alongOffset: alongOffset, width: cutout.width, bar: bar)
                    ? full.midX - width / 2
                    : full.midX + cutout.width / 2 - cutoutOverlap + alongOffset - slack
            } else if cutoutProximity(hardwareNotch, edge: edge, alongOffset: alongOffset) != nil {
                wanted = full.midX - width / 2
            } else if let cutout = hardwareNotch {
                let bar: CGFloat = width - 2 * slack
                let stand = cutoutStanding(alongOffset: alongOffset)
                wanted = stand.atTrailingEnd
                    ? full.midX - cutout.width / 2 + stand.overlap - bar - slack
                    : full.midX + cutout.width / 2 - stand.overlap - slack
            }
            let x = clamp(wanted,
                          min: full.minX - slack + leadingExtent,
                          max: full.maxX - width + slack - trailingExtent)
            origin = CGPoint(x: x, y: full.maxY - height)
        case .bottom:
            let x = clamp(full.midX - width / 2 + alongOffset,
                          min: full.minX - slack + leadingExtent,
                          max: full.maxX - width + slack - trailingExtent)
            origin = CGPoint(x: x, y: full.minY)
        }

        return CGRect(x: origin.x.rounded(), y: origin.y.rounded(), width: width, height: height)
    }

    /// The length a panel spans so that a bar of length `bar` fits on either side of the cutout.
    public static func cutoutSpan(_ cutout: RightKitCutoutProximity, bar: CGFloat) -> CGFloat {
        cutout.width - 2 * cutoutOverlap + 2 * (bar + 2 * cutoutDeepest)
    }

    /// How far a piece's end is buried in the cutout.
    public static func cutoutBuried(_ cutout: RightKitCutoutProximity) -> CGFloat {
        cutout.joined ? cutout.overlap : cutoutOverlap
    }

    /// The piece that carries the cells and the piece on the cutout's other side, in screen order.
    ///
    /// The other piece is as long as the drawn one, or `otherLimit` if that is shorter, while the bar is
    /// joined or `revealsOther`; otherwise it has no length.
    public static func cutoutWings(
        _ cutout: RightKitCutoutProximity,
        span: CGFloat,
        slack: CGFloat,
        drawn: CGFloat,
        depth: CGFloat,
        bar: CGFloat,
        holdsOff: Bool,
        revealsOther: Bool,
        otherLimit: CGFloat?,
        otherDepth: CGFloat
    ) -> [RightKitCutoutWing] {
        let middle = (span + 2 * slack) / 2
        let half = cutout.width / 2
        func lead(onTheLeft: Bool, overlap: CGFloat, length: CGFloat) -> CGFloat {
            onTheLeft ? overlap - half - length + middle : half - overlap + middle
        }

        let carryingLeft = cutout.joined ? cutout.atTrailingEnd : (holdsOff ? false : cutout.atTrailingEnd)
        let carrying = RightKitCutoutWing(
            id: 0, lead: lead(onTheLeft: carryingLeft, overlap: cutout.overlap, length: drawn),
            onTheLeft: carryingLeft, carriesCells: true, length: drawn, depth: depth)

        let carryingSide = cutout.joined || !holdsOff
            ? cutout.atTrailingEnd
            : cutout.width / 2 - cutout.overlap + bar / 2 < 0
        let otherLeft = !carryingSide
        let widened = cutout.joined || revealsOther ? min(drawn, otherLimit ?? drawn) : 0
        let other = RightKitCutoutWing(
            id: 1, lead: lead(onTheLeft: otherLeft, overlap: cutoutBuried(cutout), length: widened),
            onTheLeft: otherLeft, carriesCells: false, length: widened, depth: otherDepth)
        return otherLeft ? [other, carrying] : [carrying, other]
    }

    /// The neck between an open bar and the cutout, while the gap is short enough to stretch across.
    public static func cutoutNeck(_ cutout: RightKitCutoutProximity, holeMiddle: CGFloat,
                                  bar: RightKitCutoutWing, holdsOff: Bool, isOpen: Bool) -> RightKitCutoutNeck? {
        guard holdsOff || cutout.joined, isOpen else { return nil }
        let half = cutout.width / 2
        let onTheRight = bar.middle >= holeMiddle
        let wall = onTheRight ? holeMiddle + half : holeMiddle - half
        let tip = onTheRight ? bar.lead : bar.lead + bar.length
        let far = onTheRight ? bar.lead + bar.length : bar.lead
        guard onTheRight ? far > wall : far < wall else { return nil }
        let gap = onTheRight ? tip - wall : wall - tip
        guard gap < cutoutStretch else { return nil }
        return RightKitCutoutNeck(wall: wall, tip: tip, side: onTheRight ? 1 : -1,
                                  apart: max(0, gap) / cutoutStretch)
    }
}
#endif
