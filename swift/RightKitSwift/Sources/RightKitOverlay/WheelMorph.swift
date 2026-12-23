#if os(macOS)
import SwiftUI

public struct RightKitWheelPetal: Sendable {
    public struct Neck: Sendable {
        public var from: CGFloat
        public var to: CGFloat
        public var base: CGFloat
        public var pinch: CGFloat
        public var top: CGFloat
    }

    public var half: CGFloat
    public var inner: CGFloat
    public var outer: CGFloat
    public var rounding: CGFloat
    public var neck: Neck?
    public var blur: CGFloat
}

/// The frame-by-frame shape of a radial menu that splits from a core into wedges as it opens and
/// gathers back as it closes. `t` runs from 0 to 1 over the whole transition. The host supplies the
/// timing and sizes.
public struct RightKitWheelMorph: Sendable {
    public struct Tuning: Sendable {
        public var centreRadius: CGFloat = 30
        public var stagger: CGFloat = 0.025
        public var coreSpan: CGFloat = 0.28
        public var ringFrom: CGFloat = 0.6
        public var ringSpan: CGFloat = 0.3
        public var faceFrom: CGFloat = 0.9
        public var faceSpan: CGFloat = 0.1
        public var splitEnd: CGFloat = 0.4
        public var drawFrom: CGFloat = 0.35
        public var drawSpan: CGFloat = 0.5
        public var neckFrom: CGFloat = 0.3
        public var neckSpan: CGFloat = 0.3
        public var drawnIn: CGFloat = 0.985
        public var blur: CGFloat = 6
        public var blurRise: CGFloat = 0.15
        public var blurFall: CGFloat = 0.9
        public var arriveSpan: CGFloat = 0.3
        public var seam: Double = 0.015
        public var petalHalfSweep: CGFloat = 0.33
        public var petalHalfDepth: CGFloat = 34
        public var petalRounding: CGFloat = 10
        public var dropHalfDepth: CGFloat = 4
        public var dropHalfWidth: CGFloat = 4
        public var neckBase: CGFloat = 16
        public var neckPinch: CGFloat = 8
        public var neckRoot: CGFloat = 3
        public var neckTip: CGFloat = 4

        public init() {}
    }

    public let tuning: Tuning
    private static let easeIn = RightKitUnitBezier(0.4, 0, 1, 1)

    public init(tuning: Tuning = Tuning()) {
        self.tuning = tuning
    }

    /// How far wedge `index` of `count` is from its resting shape: 1 is gathered, 0 is in place.
    public func q(index: Int, count: Int, t: CGFloat, closing: Bool) -> CGFloat {
        let order = CGFloat(min(index, count - index))
        let last = CGFloat(count / 2)
        let clock = Self.clamp(t)
        if closing {
            let run = 1 - clock
            let delay = tuning.stagger * (last - order)
            return Self.clamp((run - delay) / (1 - delay))
        }
        let delay = tuning.stagger * order
        return 1 - Self.clamp((clock - delay) / (1 - delay))
    }

    public func core(t: CGFloat, closing: Bool) -> CGFloat {
        let clock = Self.clamp(t)
        if closing {
            let run = 1 - clock
            return tuning.centreRadius * (1 - Self.step((run - (1 - tuning.coreSpan)) / tuning.coreSpan))
        }
        return tuning.centreRadius * Self.step(clock / tuning.coreSpan)
    }

    public func arrive(q: CGFloat) -> CGFloat { 1 - Self.step(q / tuning.arriveSpan) }

    public func ring(t: CGFloat, closing: Bool) -> CGFloat {
        closing ? 0 : Self.step((Self.clamp(t) - tuning.ringFrom) / tuning.ringSpan)
    }

    public func face(t: CGFloat, closing: Bool) -> CGFloat {
        closing ? 0 : Self.step((Self.clamp(t) - tuning.faceFrom) / tuning.faceSpan)
    }

    public func petal(q: CGFloat, geometry: RightKitRadialGeometry, coreRadius core: CGFloat) -> RightKitWheelPetal? {
        guard q < tuning.drawnIn else { return nil }
        let split = Self.easeIn.value(Self.clamp(q / tuning.splitEnd))
        let draw = Self.step((q - tuning.drawFrom) / tuning.drawSpan)
        let band = geometry.outer - tuning.centreRadius
        let half = Self.lerp(CGFloat(geometry.sweep / 2 + tuning.seam), tuning.petalHalfSweep, split)
        let thick = Self.lerp(band / 2, tuning.petalHalfDepth, split)
        let place = Self.lerp((geometry.outer + tuning.centreRadius) / 2, geometry.ringRadius, split)
        let rounding = tuning.petalRounding * split
        let drawn = Self.lerp(place, core - 2, Self.easeIn.value(draw))
        let depth = Self.lerp(thick, tuning.dropHalfDepth, draw)
        let width = Self.lerp(half, tuning.dropHalfWidth / max(drawn, 1), draw)
        var neck: RightKitWheelPetal.Neck?
        let reach = Self.step((q - tuning.neckFrom) / tuning.neckSpan)
        if reach > 0.02 && draw < 0.95 {
            let from = core - tuning.neckRoot
            let tip = drawn - depth + tuning.neckTip
            neck = RightKitWheelPetal.Neck(from: from, to: from + (tip - from) * reach,
                                           base: tuning.neckBase, pinch: tuning.neckPinch, top: depth)
        }
        return RightKitWheelPetal(
            half: max(width, 0.02),
            inner: drawn - depth + rounding / 2,
            outer: drawn + depth - rounding / 2,
            rounding: rounding,
            neck: neck,
            blur: tuning.blur * Self.step(q / tuning.blurRise)
                * (1 - Self.step((q - tuning.blurFall) / (1 - tuning.blurFall))))
    }

    public static func clamp(_ x: CGFloat) -> CGFloat { min(max(x, 0), 1) }
    public static func lerp(_ a: CGFloat, _ b: CGFloat, _ t: CGFloat) -> CGFloat { a + (b - a) * t }
    public static func step(_ x: CGFloat) -> CGFloat {
        let t = clamp(x)
        return t * t * (3 - 2 * t)
    }
}
#endif
