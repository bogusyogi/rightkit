import Foundation

/// One card that wants a shared place on screen. It waits while the place is taken, tries again,
/// and can expire once shown.
@MainActor
public final class RightKitCardSlot<Card: Equatable> {
    private let retryAfter: TimeInterval?
    private let retriesWhenBlocked: Bool
    /// Draws the card, or removes it for nil; answers whether it is on screen.
    private let present: @MainActor (Card?) -> Bool
    /// Whether another card holds the place.
    private let blocked: @MainActor () -> Bool
    public private(set) var card: Card?
    private var onScreen = false
    private var expiryToken = UUID()

    /// With `retryAfter` nil the slot never tries again by itself: a host that polls calls `redraw`.
    public init(
        retryAfter: TimeInterval? = 5, retriesWhenBlocked: Bool,
        blocked: @escaping @MainActor () -> Bool, present: @escaping @MainActor (Card?) -> Bool
    ) {
        self.retryAfter = retryAfter
        self.retriesWhenBlocked = retriesWhenBlocked
        self.blocked = blocked
        self.present = present
    }

    public var holdsScreen: Bool { card != nil && onScreen }

    public func show(_ next: Card) {
        card = next
        onScreen = false
        redraw()
    }

    public func redraw() {
        guard let card, !onScreen else { return }
        guard !blocked() else {
            if retriesWhenBlocked { scheduleRetry() }
            return
        }
        onScreen = present(card)
        if !onScreen { scheduleRetry() }
    }

    private func scheduleRetry() {
        guard let retryAfter else { return }
        DispatchQueue.main.asyncAfter(deadline: .now() + retryAfter) { [weak self] in
            MainActor.assumeIsolated { self?.redraw() }
        }
    }

    /// The place was taken away from whatever was on screen.
    public func slotChanged() {
        guard onScreen else { return }
        onScreen = false
        if card != nil { scheduleRetry() }
    }

    public func withdraw() {
        let drawn = onScreen
        card = nil
        onScreen = false
        expiryToken = UUID()
        if drawn { _ = present(nil) }
    }

    /// Withdraws the current card after `seconds` and runs `then`, unless it was withdrawn first.
    public func expire(after seconds: UInt64, then: @escaping @MainActor () -> Void) {
        let token = UUID()
        expiryToken = token
        let expiring = card
        Task { @MainActor [weak self] in
            try? await Task.sleep(nanoseconds: seconds * 1_000_000_000)
            guard let self, self.expiryToken == token, self.card == expiring else { return }
            self.withdraw()
            then()
        }
    }
}
