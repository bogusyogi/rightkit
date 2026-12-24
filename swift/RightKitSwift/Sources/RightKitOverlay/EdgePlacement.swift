#if os(macOS)
import AppKit

extension RightKitScreenEdge {
    /// The size of something `length` along this edge and `depth` out from it.
    public func size(length: CGFloat, depth: CGFloat) -> CGSize {
        isVertical ? CGSize(width: depth, height: length) : CGSize(width: length, height: depth)
    }
}

/// Maps positions measured along an edge and in from it onto a panel flush with that edge, in the
/// panel's top-left coordinates.
public protocol RightKitEdgePlacing {
    var screenEdge: RightKitScreenEdge { get }
    var panelSize: CGSize { get }
}

extension RightKitEdgePlacing {
    public func point(along: CGFloat, across: CGFloat) -> CGPoint {
        switch screenEdge {
        case .right:  return CGPoint(x: panelSize.width - across, y: along)
        case .left:   return CGPoint(x: across, y: along)
        case .top:    return CGPoint(x: along, y: across)
        case .bottom: return CGPoint(x: along, y: panelSize.height - across)
        }
    }

    public func rect(along: CGFloat, across: CGFloat, length: CGFloat, depth: CGFloat) -> CGRect {
        switch screenEdge {
        case .right:
            return CGRect(x: panelSize.width - across - depth, y: along, width: depth, height: length)
        case .left:
            return CGRect(x: across, y: along, width: depth, height: length)
        case .top:
            return CGRect(x: along, y: across, width: length, height: depth)
        case .bottom:
            return CGRect(x: along, y: panelSize.height - across - depth, width: length, height: depth)
        }
    }

    public func along(of point: CGPoint) -> CGFloat {
        screenEdge.isVertical ? point.y : point.x
    }

    public func across(of point: CGPoint) -> CGFloat {
        switch screenEdge {
        case .right:  return panelSize.width - point.x
        case .left:   return point.x
        case .top:    return point.y
        case .bottom: return panelSize.height - point.y
        }
    }
}
#endif
