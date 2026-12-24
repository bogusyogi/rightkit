#if os(macOS)
/// What a folding overlay does for a card that waits for an answer.
@MainActor
public final class RightKitOfferedCard<Card> {
    public enum Presence: Sendable {
        /// A hidden overlay keeps the card back and puts it up when it shows again.
        case waitsWhileHidden
        /// The card brings a hidden overlay on screen, and is refused with no panel.
        case comesOnScreen
    }

    private let presence: Presence
    private let folding: RightKitFoldingOverlay
    private let current: @MainActor () -> Card?
    private let put: @MainActor (Card?) -> Void
    private let remove: @MainActor () -> Void
    private let arrived: @MainActor () -> Void
    private let changed: @MainActor () -> Void
    private let left: @MainActor () -> Void
    private var offered: Card?

    /// `put` draws the card, `remove` takes it away unseen, `arrived` opens for a new one, `changed`
    /// follows every offer and `left` follows a card that is gone.
    public init(_ presence: Presence, folding: RightKitFoldingOverlay,
                current: @escaping @MainActor () -> Card?,
                put: @escaping @MainActor (Card?) -> Void,
                remove: @escaping @MainActor () -> Void,
                arrived: @escaping @MainActor () -> Void,
                changed: @escaping @MainActor () -> Void,
                left: @escaping @MainActor () -> Void) {
        self.presence = presence
        self.folding = folding
        self.current = current
        self.put = put
        self.remove = remove
        self.arrived = arrived
        self.changed = changed
        self.left = left
    }

    /// Puts `card` up, or takes the card down for nil. False when it could not be shown.
    @discardableResult
    public func offer(_ card: Card?) -> Bool {
        offered = card
        let next = presence == .waitsWhileHidden && folding.presence == .hidden ? nil : card
        let arriving = current() == nil && next != nil
        if presence == .comesOnScreen, arriving {
            guard folding.host?.hasPanel == true else { return false }
            folding.stayOnScreen()
        }
        put(next)
        if arriving, folding.host?.hasPanel == true { arrived() }
        changed()
        if next == nil {
            left()
            folding.hideWhenIdle()
        }
        return true
    }

    /// Runs `change`, which sets the overlay's presence to `next`, keeping the card to its rule.
    public func follow(_ next: RightKitOverlayPresence, change: () -> Void) {
        let waits = presence == .waitsWhileHidden
        if waits, next == .hidden, current() != nil { remove() }
        change()
        if waits, next != .hidden, offered != nil, current() == nil { offer(offered) }
    }
}
#endif
