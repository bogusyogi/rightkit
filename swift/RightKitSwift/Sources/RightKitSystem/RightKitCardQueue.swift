import Foundation

/// Cards shown one at a time in a shared place: a queue, expiry that hovering holds back, and
/// waiting while something else has the place.
@MainActor
public final class RightKitCardQueue<Card: Equatable> {
    private let shownFor: TimeInterval
    private let afterHover: TimeInterval
    /// Draws the card, or removes it for nil; answers whether it is on screen.
    public var present: (@MainActor (Card?) -> Bool)?
    /// Whether another card holds the place.
    public var blocked: @MainActor () -> Bool = { false }
    public private(set) var shown: Card?
    private var queue: [Card] = []
    private var expiry: Timer?
    private var hovered = false

    public init(shownFor: TimeInterval, afterHover: TimeInterval) {
        self.shownFor = shownFor
        self.afterHover = afterHover
    }

    public func enqueue(_ card: Card) {
        guard card != shown, !queue.contains(card) else { return }
        queue.append(card)
    }

    /// Shows the next queued card when the place is free.
    public func offer() {
        guard shown == nil, let next = queue.first, !blocked() else { return }
        queue.removeFirst()
        show(next)
    }

    /// Draws `card`, also to redraw the one already shown.
    @discardableResult
    public func show(_ card: Card) -> Bool {
        guard present?(card) == true else {
            if shown == nil { queue.insert(card, at: 0) }
            return false
        }
        shown = card
        scheduleExpiry(after: shownFor)
        return true
    }

    public func hover(_ on: Bool) {
        hovered = on
        guard shown != nil else { return }
        if on {
            expiry?.invalidate()
            expiry = nil
        } else {
            scheduleExpiry(after: afterHover)
        }
    }

    public func clear() {
        expiry?.invalidate()
        expiry = nil
        hovered = false
        guard shown != nil else { return }
        shown = nil
        if !blocked() { _ = present?(nil) }
    }

    private func scheduleExpiry(after seconds: TimeInterval) {
        expiry?.invalidate()
        expiry = Timer.scheduledTimer(withTimeInterval: seconds, repeats: false) { [weak self] _ in
            MainActor.assumeIsolated { self?.expire() }
        }
    }

    private func expire() {
        expiry = nil
        guard shown != nil, !hovered else { return }
        clear()
    }
}
