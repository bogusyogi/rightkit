#if os(macOS)
import SwiftUI

/// Layout and hit testing of a radial menu: `count` wedges around a centre, the first one straight up.
public struct RightKitRadialGeometry: Sendable {
    public let count: Int
    public let outer: CGFloat
    public let reach: CGFloat
    public let margin: CGFloat
    public let centreRadius: CGFloat
    public let bandOffset: CGFloat

    public init(count: Int, outer: CGFloat, reach: CGFloat, margin: CGFloat,
                centreRadius: CGFloat, bandOffset: CGFloat) {
        self.count = count
        self.outer = outer
        self.reach = reach
        self.margin = margin
        self.centreRadius = centreRadius
        self.bandOffset = bandOffset
    }

    public var size: CGFloat { 2 * (outer + reach) + 2 * margin }
    public var centre: CGPoint { CGPoint(x: size / 2, y: size / 2) }
    public var sweep: Double { 2 * .pi / Double(max(count, 1)) }
    public func start(_ index: Int) -> Double { -.pi / 2 - sweep / 2 + Double(index) * sweep }
    public func mid(_ index: Int) -> Double { start(index) + sweep / 2 }
    public var ringRadius: CGFloat { (centreRadius + outer) / 2 + bandOffset }

    public func anchor(_ index: Int) -> CGPoint {
        CGPoint(x: centre.x + CGFloat(cos(mid(index))) * ringRadius,
                y: centre.y + CGFloat(sin(mid(index))) * ringRadius)
    }

    public func segment(at point: CGPoint) -> Int? {
        let dx = Double(point.x - centre.x), dy = Double(point.y - centre.y)
        let distance = (dx * dx + dy * dy).squareRoot()
        guard count > 0, distance >= Double(centreRadius), distance <= Double(outer) else { return nil }
        var turn = atan2(dy, dx) - start(0)
        while turn < 0 { turn += 2 * .pi }
        while turn >= 2 * .pi { turn -= 2 * .pi }
        return min(Int(turn / sweep), count - 1)
    }

    public func isCentre(at point: CGPoint) -> Bool {
        let dx = Double(point.x - centre.x), dy = Double(point.y - centre.y)
        return (dx * dx + dy * dy).squareRoot() < Double(centreRadius)
    }
}

/// An outer arc of round slots that opens beside one wedge.
public struct RightKitRadialSlotRing: Sendable {
    public let slotSize: CGFloat
    public let gap: CGFloat
    public let step: Double
    public var reach: CGFloat { gap + slotSize }

    public init(slotSize: CGFloat, gap: CGFloat, step: Double) {
        self.slotSize = slotSize
        self.gap = gap
        self.step = step
    }

    public func centre(_ index: Int, of count: Int, around bearing: Double,
                       in geometry: RightKitRadialGeometry) -> CGPoint {
        let radius = geometry.outer + gap + slotSize / 2
        let angle = bearing + (Double(index) - Double(count - 1) / 2) * step
        return CGPoint(x: geometry.centre.x + CGFloat(cos(angle)) * radius,
                       y: geometry.centre.y + CGFloat(sin(angle)) * radius)
    }

    public func slot(at point: CGPoint, count: Int, around bearing: Double,
                     in geometry: RightKitRadialGeometry) -> Int? {
        for index in 0..<count {
            let spot = centre(index, of: count, around: bearing, in: geometry)
            let dx = point.x - spot.x, dy = point.y - spot.y
            if (dx * dx + dy * dy).squareRoot() <= slotSize / 2 + 2 { return index }
        }
        return nil
    }

    /// The band the pointer may cross on its way from the wedge to a slot.
    public func isInZone(_ point: CGPoint, count: Int, around bearing: Double,
                         in geometry: RightKitRadialGeometry) -> Bool {
        let dx = Double(point.x - geometry.centre.x), dy = Double(point.y - geometry.centre.y)
        let distance = (dx * dx + dy * dy).squareRoot()
        guard distance > Double(geometry.outer), distance <= Double(geometry.outer + reach + 4) else { return false }
        var turn = atan2(dy, dx) - bearing
        while turn > .pi { turn -= 2 * .pi }
        while turn < -.pi { turn += 2 * .pi }
        return abs(turn) <= (Double(count - 1) / 2 + 1) * step
    }
}

public enum RightKitRadialPaths {
    public static func wedge(centre: CGPoint, mid: Double, half: Double, inner: CGFloat, outer: CGFloat) -> Path {
        let low = max(min(inner, outer), 0.5)
        let high = max(max(inner, outer), low + 0.5)
        let span = min(half, .pi - 0.001)
        var path = Path()
        path.addArc(center: centre, radius: high, startAngle: .radians(mid - span),
                    endAngle: .radians(mid + span), clockwise: false)
        path.addArc(center: centre, radius: low, startAngle: .radians(mid + span),
                    endAngle: .radians(mid - span), clockwise: true)
        path.closeSubpath()
        return path
    }

    /// A band from `a` to `b` that narrows to `pinch` half way.
    public static func strand(from a: CGPoint, to b: CGPoint, base: CGFloat, pinch: CGFloat, top: CGFloat) -> Path {
        let dx = b.x - a.x, dy = b.y - a.y
        let length = max((dx * dx + dy * dy).squareRoot(), 0.001)
        let px = -dy / length, py = dx / length
        func side(_ point: CGPoint, _ half: CGFloat, _ sign: CGFloat) -> CGPoint {
            CGPoint(x: point.x + px * half * sign, y: point.y + py * half * sign)
        }
        let middle = CGPoint(x: a.x + dx / 2, y: a.y + dy / 2)
        var path = Path()
        path.move(to: side(a, base / 2, 1))
        path.addQuadCurve(to: side(b, top / 2, 1), control: side(middle, pinch / 2, 1))
        path.addLine(to: side(b, top / 2, -1))
        path.addQuadCurve(to: side(a, base / 2, -1), control: side(middle, pinch / 2, -1))
        path.closeSubpath()
        return path
    }
}

/// A CSS-style cubic Bezier timing curve, for hosts that drive a drawing from one clock.
public struct RightKitUnitBezier: Sendable {
    private let ax, bx, cx, ay, by, cy: CGFloat

    public init(_ x1: CGFloat, _ y1: CGFloat, _ x2: CGFloat, _ y2: CGFloat) {
        cx = 3 * x1
        bx = 3 * (x2 - x1) - cx
        ax = 1 - cx - bx
        cy = 3 * y1
        by = 3 * (y2 - y1) - cy
        ay = 1 - cy - by
    }

    public func value(_ x: CGFloat) -> CGFloat {
        if x <= 0 { return 0 }
        if x >= 1 { return 1 }
        var t = x
        for _ in 0..<8 {
            let error = ((ax * t + bx) * t + cx) * t - x
            if abs(error) < 1e-5 { break }
            let slope = (3 * ax * t + 2 * bx) * t + cx
            if abs(slope) < 1e-6 { break }
            t -= error / slope
        }
        t = min(max(t, 0), 1)
        return ((ay * t + by) * t + cy) * t
    }
}
#endif
