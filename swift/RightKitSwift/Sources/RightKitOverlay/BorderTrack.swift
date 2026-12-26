#if os(macOS)
import AppKit

/// A display's border as one loop, clockwise from its top left corner. Points are measured from the
/// display's top left.
public struct RightKitBorderTrack: Equatable, Sendable {
    public var width: CGFloat
    public var height: CGFloat

    public init(width: CGFloat, height: CGFloat) {
        self.width = width
        self.height = height
    }

    public var perimeter: CGFloat { 2 * (width + height) }

    public enum Corner: CaseIterable, Sendable {
        case topRight, bottomRight, bottomLeft, topLeft
    }

    /// A length that lies round a corner: how much of it is on each side.
    public struct Bend: Equatable, Sendable {
        public var corner: Corner
        public var before: CGFloat
        public var after: CGFloat

        public init(corner: Corner, before: CGFloat, after: CGFloat) {
            self.corner = corner
            self.before = before
            self.after = after
        }
    }

    public func position(of corner: Corner) -> CGFloat {
        switch corner {
        case .topRight:    return width
        case .bottomRight: return width + height
        case .bottomLeft:  return 2 * width + height
        case .topLeft:     return 0
        }
    }

    public static func edges(of corner: Corner) -> (before: RightKitScreenEdge, after: RightKitScreenEdge) {
        switch corner {
        case .topRight:    return (.top, .right)
        case .bottomRight: return (.right, .bottom)
        case .bottomLeft:  return (.bottom, .left)
        case .topLeft:     return (.left, .top)
        }
    }

    public func position(on edge: RightKitScreenEdge, of point: CGPoint) -> CGFloat {
        switch edge {
        case .top:    return min(max(point.x, 0), width)
        case .right:  return width + min(max(point.y, 0), height)
        case .bottom: return 2 * width + height - min(max(point.x, 0), width)
        case .left:   return wrapped(2 * width + 2 * height - min(max(point.y, 0), height))
        }
    }

    /// The position `along` an edge, from the left, or from the top on a side edge.
    public func position(on edge: RightKitScreenEdge, along: CGFloat) -> CGFloat {
        position(on: edge, of: edge.isVertical ? CGPoint(x: 0, y: along) : CGPoint(x: along, y: 0))
    }

    public func place(at position: CGFloat) -> (edge: RightKitScreenEdge, along: CGFloat) {
        let s = wrapped(position)
        if s < width { return (.top, s) }
        if s < width + height { return (.right, s - width) }
        if s < 2 * width + height { return (.bottom, 2 * width + height - s) }
        return (.left, 2 * width + 2 * height - s)
    }

    public func wrapped(_ position: CGFloat) -> CGFloat {
        let r = position.truncatingRemainder(dividingBy: perimeter)
        return r < 0 ? r + perimeter : r
    }

    /// A difference between two positions, the shorter way round.
    public func shortest(_ difference: CGFloat) -> CGFloat {
        var d = difference
        if d > perimeter / 2 { d -= perimeter }
        if d < -perimeter / 2 { d += perimeter }
        return d
    }

    public func corner(for position: CGFloat, length: CGFloat) -> Bend? {
        for corner in Corner.allCases {
            var d = wrapped(self.position(of: corner) - position)
            if d > perimeter / 2 { d -= perimeter }
            if abs(d) < length / 2 {
                let before = d + length / 2
                return Bend(corner: corner, before: before, after: length - before)
            }
        }
        return nil
    }

    /// What is drawn at `position` when its length differs from edge to edge: round a corner it
    /// eases from one edge's length to the other's. `turned` is how far that has gone.
    public func bend(at position: CGFloat, stretch: CGFloat = 0,
                     length: (RightKitScreenEdge) -> CGFloat) -> (bend: Bend?, length: CGFloat, turned: CGFloat) {
        let drawn = 1 + stretch
        var total = length(place(at: position).edge) * drawn
        guard var round = corner(for: position, length: total) else { return (nil, total, 0) }
        let (first, second) = Self.edges(of: round.corner)
        var turned: CGFloat = 0
        for _ in 0..<2 {
            let t = min(max(round.after / max(total, 1), 0), 1)
            turned = t * t * (3 - 2 * t)
            total = (length(first) + (length(second) - length(first)) * turned) * drawn
            guard let again = corner(for: position, length: total) else { return (nil, total, turned) }
            round = again
        }
        return (round, total, turned)
    }

    /// Where something let go across a corner lands: clear of the corner, on the side that holds
    /// more of it.
    public func landing(across bend: Bend, length: (RightKitScreenEdge) -> CGFloat) -> CGFloat {
        let (first, second) = Self.edges(of: bend.corner)
        let onto = bend.before >= bend.after ? first : second
        let half = length(onto) / 2 + 1
        let corner = position(of: bend.corner)
        return wrapped(onto == first ? corner - half : corner + half)
    }

    /// `position` moved so that `length` lies within its edge and leaves `trailingRoom` past its far
    /// end; the middle of the edge when there is no such place.
    public func resting(_ position: CGFloat, length: (RightKitScreenEdge) -> CGFloat,
                        trailingRoom: CGFloat) -> CGFloat {
        let (edge, along) = place(at: position)
        let half = length(edge) / 2
        let size = self.length(of: edge)
        let low = half, high = size - half - trailingRoom
        let held = low <= high ? min(max(along, low), high) : size / 2
        return self.position(on: edge, along: held)
    }

    public func length(of edge: RightKitScreenEdge) -> CGFloat { edge.isVertical ? height : width }

    /// How far `position` is from the middle of its edge.
    public func offsetFromMiddle(_ position: CGFloat) -> CGFloat {
        let (edge, along) = place(at: position)
        return along - length(of: edge) / 2
    }

    /// Whether a bar at `position` stands beside a cutout in the top edge. `freelyNear` judges its
    /// offset, measured from the cutout.
    public func isBesideCutout(_ position: CGFloat, cutoutWidth: CGFloat, overlap: CGFloat, bar: CGFloat,
                               freelyNear: (_ freeOffset: CGFloat) -> Bool) -> Bool {
        guard place(at: position).edge == .top else { return false }
        return freelyNear(RightKitCutoutRest.freeOffset(ofMiddle: offsetFromMiddle(position),
                                                        cutoutWidth: cutoutWidth, overlap: overlap, bar: bar))
    }

    public func distance(to edge: RightKitScreenEdge, of point: CGPoint) -> CGFloat {
        switch edge {
        case .top:    return max(0, point.y)
        case .bottom: return max(0, height - point.y)
        case .left:   return max(0, point.x)
        case .right:  return max(0, width - point.x)
        }
    }
}
#endif
