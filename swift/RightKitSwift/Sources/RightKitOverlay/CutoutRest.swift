import Foundation
#if canImport(CoreGraphics)
import CoreGraphics
#endif

/// A bar that rests joined to a camera cutout or free of it. Offsets are along the top edge; the
/// host's own rules say where the bar joins.
public enum RightKitCutoutRest {
    /// The offset the host saves. A bar held off the cutout measures from the cutout until it is put
    /// down, so there is none to save.
    public static func offsetToKeep(_ offset: CGFloat, isHeldOff: Bool) -> CGFloat? {
        isHeldOff ? nil : offset
    }

    /// Whether the host moves a released bar back to its place itself. A bar held off the cutout is
    /// left where it was let go for `putDown` to settle.
    public static func relocatesOnRelease(isHeldOff: Bool) -> Bool {
        !isHeldOff
    }

    /// The free bar's offset, measured from the cutout, for a bar whose middle is `offset` from the
    /// middle of the edge.
    public static func freeOffset(ofMiddle offset: CGFloat, cutoutWidth: CGFloat,
                                  overlap: CGFloat, bar: CGFloat) -> CGFloat {
        offset - cutoutWidth / 2 + overlap - bar / 2
    }

    public struct PickUp: Equatable, Sendable {
        public var offset: CGFloat
        /// It comes off the cutout, so the change is to be seen.
        public var animates: Bool
    }

    /// Nil when it is held off the cutout already. `free` is its offset once held off.
    public static func pickUp(isHeldOff: Bool, isJoined: Bool, free: () -> CGFloat) -> PickUp? {
        isHeldOff ? nil : PickUp(offset: free(), animates: isJoined)
    }

    public enum PutDown: Equatable, Sendable {
        /// It was not held off: its offset stands.
        case asItIs
        /// It snaps onto the cutout.
        case joins(CGFloat)
        /// It stands where it was let go.
        case stands(CGFloat)
    }

    /// `landing` is the joined offset for a free offset near the cutout, nil when it is not near;
    /// `standing` turns a free offset into a resting one.
    public static func putDown(isHeldOff: Bool, offset: CGFloat, landing: (CGFloat) -> CGFloat?,
                               standing: (CGFloat) -> CGFloat) -> PutDown {
        guard isHeldOff else { return .asItIs }
        if let joined = landing(offset) { return .joins(joined) }
        return .stands(standing(offset))
    }
}

#if os(macOS)
extension RightKitCutoutGeometry {
    /// Stands a bar carried round the border at `position` and returns its offset. A new edge is
    /// applied first, dropping the hover and any hold off the cutout, so that `bar` and `drift` measure
    /// the bar on that edge. Beside `notch` the bar is held off it and drawn to its resting places;
    /// on any other edge the drift of a shrunk bar is taken off.
    @MainActor
    public static func carry(
        to position: CGFloat, on track: RightKitBorderTrack, from edge: RightKitScreenEdge,
        dropHover: () -> Void, holdOff: (Bool) -> Void, turn: (RightKitScreenEdge) -> Void,
        notch: () -> RightKitHardwareNotch?, bar: () -> CGFloat, drift: () -> CGFloat
    ) -> CGFloat {
        let next = track.place(at: position).edge
        if next != edge {
            dropHover()
            holdOff(false)
            turn(next)
        }
        let offset = track.offsetFromMiddle(position)
        guard let cutout = notch()?.counting(on: next) else { return offset - drift() }
        let length = bar()
        let free = RightKitCutoutRest.freeOffset(ofMiddle: offset, cutoutWidth: cutout.width,
                                                 overlap: cutoutOverlap, bar: length)
        holdOff(true)
        return magnetised(free, width: cutout.width, bar: length)
    }
}
#endif
