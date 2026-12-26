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

    /// A bar shrinks only when the host lets it and it is not beside a cutout. `preview`, while there
    /// is one, stands in for the stored state.
    public init(enabled: Bool, hasCutout: Bool, stored: Bool, preview: Bool?) {
        self.init(isAllowed: enabled && !hasCutout, wantsShrunk: preview ?? stored)
    }

    /// It takes a pinned cell and at least one more to hide.
    public func canShrink<Cell>(_ cells: [Cell], pinned: (Cell) -> Bool) -> Bool {
        isAllowed && cells.count > 1 && cells.contains(where: pinned)
    }

    public func isShrunk<Cell>(_ cells: [Cell], pinned: (Cell) -> Bool) -> Bool {
        wantsShrunk && canShrink(cells, pinned: pinned)
    }

    public func shown<Cell>(of cells: [Cell], pinned: (Cell) -> Bool) -> [Cell] {
        guard isShrunk(cells, pinned: pinned) else { return cells }
        return Array(cells.filter(pinned).prefix(1))
    }

    /// Where the pinned cell of a shrunk bar stands among `shown`, to carry the warnings of the cells
    /// it hides. Nil while the bar of `cells` is whole or there is nothing to warn of.
    public func warningCell<Cell>(of cells: [Cell], shown: [Cell], hasWarnings: @autoclosure () -> Bool,
                                  pinned: (Cell) -> Bool) -> Int? {
        guard isShrunk(cells, pinned: pinned), hasWarnings() else { return nil }
        return shown.firstIndex(where: pinned)
    }

    /// How far a centred bar moves so that its leading end stays where the full bar's was. Only an
    /// open bar with no cutout drifts.
    public static func leadingEndDrift(full: CGFloat, shown: CGFloat, isOpen: Bool, hasCutout: Bool) -> CGFloat {
        guard isOpen, !hasCutout else { return 0 }
        return -(full - shown) / 2
    }
}
