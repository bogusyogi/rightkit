import Foundation
#if canImport(CoreGraphics)
import CoreGraphics
#endif

/// A bar that rests joined to a camera cutout or free of it. Offsets are along the top edge; the
/// host's own rules say where the bar joins.
public enum RightKitCutoutRest {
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
