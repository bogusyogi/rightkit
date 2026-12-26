/// The hold a pointer has on whichever card is up.
public struct RightKitCardHold: Equatable, Sendable {
    public var isHeld = false

    public init() {}

    /// A card that is new or changed is not held yet, whatever held the one before it.
    public mutating func cardChanged<Card: Equatable>(from old: Card?, to new: Card?) {
        if old != new { isHeld = false }
    }
}
