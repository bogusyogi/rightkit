import Foundation
#if canImport(CoreGraphics)
import CoreGraphics
#endif

/// The arithmetic of where an island takes the pointer.
public enum RightKitIslandHitAreas {
    /// `rect` as far as the panel holds it, `.zero` when it is off the panel.
    public static func clipped(_ rect: CGRect, toPanel size: CGSize) -> CGRect {
        let reach = rect.intersection(CGRect(origin: .zero, size: size))
        return reach.isNull ? .zero : reach
    }

    /// What keeps the island open: its resting sliver while folded; open, the body with whichever
    /// buttons it shows.
    public static func live(isOpen: Bool, resting: CGRect, body: CGRect, minimize: CGRect?,
                            handle: CGRect?) -> CGRect {
        guard isOpen else { return resting }
        let shown = minimize.map { body.union($0) } ?? body
        return handle.map { shown.union($0) } ?? shown
    }

    /// The cell within half a pitch of `along`.
    public static func cell(at along: CGFloat, count: Int, pitch: CGFloat, centre: (Int) -> CGFloat) -> Int? {
        for index in 0..<max(count, 0) where abs(along - centre(index)) <= pitch / 2 {
            return index
        }
        return nil
    }
}

/// Where a card hangs from an island: along the edge it is centred, away from it `lead` lies between
/// the island and the card and belongs to the card's hit area.
public struct RightKitHangingCardSpan: Equatable, Sendable {
    public var along: CGFloat
    public var across: CGFloat
    public var length: CGFloat
    public var depth: CGFloat

    /// On a side edge the card's height runs along it. `centre` takes the card's length along the edge.
    public init(size: CGSize, isVertical: Bool, inset: CGFloat, lead: CGFloat,
                centre: (_ length: CGFloat) -> CGFloat) {
        let acrossSize = isVertical ? size.width : size.height
        let alongSize = isVertical ? size.height : size.width
        along = centre(alongSize) - alongSize / 2
        across = inset
        length = alongSize
        depth = lead + acrossSize
    }
}
