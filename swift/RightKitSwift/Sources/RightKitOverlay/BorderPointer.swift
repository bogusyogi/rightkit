#if os(macOS)
import AppKit

/// Turns a dragging pointer into a position on a display's border. It keeps the edge until another is
/// clearly nearer, reads a corner from both of its edges, and keeps the grip where it was taken.
/// Pointers are AppKit screen points.
public struct RightKitBorderPointer: Sendable {
    public enum Reading: Equatable, Sendable {
        case edge(RightKitScreenEdge)
        case corner(RightKitBorderTrack.Corner)
    }

    /// A pointer this near both edges of a corner is read as on the corner.
    public let cornerReach: CGFloat
    /// How much nearer another edge must be before the pointer moves to it.
    public let switchMargin: CGFloat

    public private(set) var edge: RightKitScreenEdge = .top
    public private(set) var reading: Reading = .edge(.top)
    public private(set) var grip: CGFloat = 0

    public init(cornerReach: CGFloat, switchMargin: CGFloat) {
        self.cornerReach = cornerReach
        self.switchMargin = switchMargin
    }

    /// Takes hold of what hangs on `edge`. `middle` is its middle along that edge, from the display's
    /// left or top; nil holds it at the pointer.
    public mutating func grab(at pointer: CGPoint, on frame: CGRect, edge: RightKitScreenEdge, middle: CGFloat?) {
        let track = RightKitBorderTrack(width: frame.width, height: frame.height)
        let local = Self.local(pointer, on: frame)
        self.edge = edge
        reading = self.reading(of: local, on: track, nearest: edge)
        guard let middle else { grip = 0; return }
        grip = track.shortest(track.position(on: edge, along: middle) - Self.place(of: local, on: track, by: reading))
    }

    /// The position the held thing goes to for `pointer`.
    public mutating func follow(_ pointer: CGPoint, on frame: CGRect) -> CGFloat {
        let track = RightKitBorderTrack(width: frame.width, height: frame.height)
        let local = Self.local(pointer, on: frame)
        let next = stickyEdge(current: edge, pointer: pointer, frame: frame)
        let now = reading(of: local, on: track, nearest: next)
        if now != reading {
            grip += track.shortest(Self.place(of: local, on: track, by: reading)
                                   - Self.place(of: local, on: track, by: now))
            reading = now
        }
        edge = next
        return track.wrapped(Self.place(of: local, on: track, by: reading) + grip)
    }

    public func reading(of point: CGPoint, on track: RightKitBorderTrack, nearest: RightKitScreenEdge) -> Reading {
        for corner in RightKitBorderTrack.Corner.allCases {
            let (before, after) = RightKitBorderTrack.edges(of: corner)
            if track.distance(to: before, of: point) < cornerReach,
               track.distance(to: after, of: point) < cornerReach {
                return .corner(corner)
            }
        }
        return .edge(nearest)
    }

    public static func place(of point: CGPoint, on track: RightKitBorderTrack, by reading: Reading) -> CGFloat {
        switch reading {
        case .edge(let edge):
            return track.position(on: edge, of: point)
        case .corner(let corner):
            let (before, after) = RightKitBorderTrack.edges(of: corner)
            return track.wrapped(track.position(of: corner)
                                 + track.distance(to: before, of: point)
                                 - track.distance(to: after, of: point))
        }
    }

    public func stickyEdge(current: RightKitScreenEdge, pointer: CGPoint, frame: CGRect) -> RightKitScreenEdge {
        let order: [RightKitScreenEdge] = [.right, .left, .top, .bottom]
        let nearest = order.min {
            Self.distance(from: $0, of: pointer, on: frame) < Self.distance(from: $1, of: pointer, on: frame)
        } ?? current
        let here = Self.distance(from: current, of: pointer, on: frame)
        let there = Self.distance(from: nearest, of: pointer, on: frame)
        return there + switchMargin < here ? nearest : current
    }

    public static func distance(from edge: RightKitScreenEdge, of point: CGPoint, on frame: CGRect) -> CGFloat {
        switch edge {
        case .top:    return frame.maxY - point.y
        case .bottom: return point.y - frame.minY
        case .left:   return point.x - frame.minX
        case .right:  return frame.maxX - point.x
        }
    }

    public static func local(_ pointer: CGPoint, on frame: CGRect) -> CGPoint {
        CGPoint(x: pointer.x - frame.minX, y: frame.maxY - pointer.y)
    }
}
#endif
