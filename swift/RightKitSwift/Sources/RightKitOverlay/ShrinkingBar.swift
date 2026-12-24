import Foundation

/// A bar of cells that can shrink to one pinned cell.
public struct RightKitShrinkingBar: Equatable, Sendable {
    /// Whether the bar may shrink at all where it stands.
    public var isAllowed: Bool
    public var wantsShrunk: Bool

    public init(isAllowed: Bool, wantsShrunk: Bool) {
        self.isAllowed = isAllowed
        self.wantsShrunk = wantsShrunk
    }

    /// It takes a pinned cell and at least one more to hide.
    public func canShrink<Cell>(_ cells: [Cell], pinned: (Cell) -> Bool) -> Bool {
        isAllowed && cells.count > 1 && cells.contains(where: pinned)
    }

    public func shown<Cell>(of cells: [Cell], pinned: (Cell) -> Bool) -> [Cell] {
        guard wantsShrunk, canShrink(cells, pinned: pinned) else { return cells }
        return Array(cells.filter(pinned).prefix(1))
    }

    /// How far a centred bar moves so that its leading end stays where the full bar's was.
    public static func leadingEndDrift(full: CGFloat, shown: CGFloat) -> CGFloat {
        -(full - shown) / 2
    }
}
