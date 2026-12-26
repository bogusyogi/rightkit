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

/// Notices that wait for a shared place and then go up one by one, oldest first. Unlike
/// ``RightKitCardQueue`` it does not time them: the place is free again when the host says so.
@MainActor
public final class RightKitWaitingNotices<Notice> {
    private let limit: Int
    private let delay: TimeInterval
    public var isFree: @MainActor () -> Bool = { false }
    /// Puts the notice up; answers whether it is on screen.
    public var present: @MainActor (Notice) -> Bool = { _ in false }
    private var queue: [Notice] = []
    private var next: DispatchWorkItem?

    /// Past `limit` the oldest is dropped. `delay` is how long the last one needs to leave.
    public init(limit: Int, delay: TimeInterval) {
        self.limit = limit
        self.delay = delay
    }

    public func offer(_ notice: Notice) {
        guard !showNow(notice) else { return }
        queue.append(notice)
        if queue.count > limit { queue.removeFirst() }
    }

    /// Shows the notice only when nothing is up and none waits.
    public func showNow(_ notice: Notice) -> Bool {
        isFree() && queue.isEmpty && present(notice)
    }

    public func withdraw(where matches: (Notice) -> Bool) { queue.removeAll(where: matches) }

    /// The place may be free now.
    public func placeFreed() {
        next?.cancel()
        next = nil
        guard !queue.isEmpty else { return }
        let work = DispatchWorkItem { [weak self] in
            MainActor.assumeIsolated { self?.showFirst() }
        }
        next = work
        DispatchQueue.main.asyncAfter(deadline: .now() + delay, execute: work)
    }

    private func showFirst() {
        next = nil
        guard isFree(), let first = queue.first, present(first) else { return }
        queue.removeFirst()
    }
}

/// Whether anything holds a shared place, counted per reason. A hold is told at once; its end one
/// turn later, so that a reason that follows another leaves no gap.
@MainActor
public final class RightKitHold {
    public private(set) var isHeld = false
    private var counts: [String: Int] = [:]
    private var observers: [@MainActor (Bool) -> Void] = []

    public init() {}

    public subscript(reason: String) -> Int {
        get { counts[reason] ?? 0 }
        set {
            counts[reason] = newValue
            guard isWanted != isHeld else { return }
            if isWanted {
                settle()
            } else {
                DispatchQueue.main.async { [weak self] in
                    MainActor.assumeIsolated { self?.settle() }
                }
            }
        }
    }

    public func observe(_ body: @escaping @MainActor (Bool) -> Void) { observers.append(body) }

    /// Counts `reason` once while something `start` began runs, until it calls `end`. A start that throws
    /// holds nothing.
    public func counting(
        _ reason: String, start: (_ end: @escaping @MainActor @Sendable () -> Void) throws -> Void
    ) rethrows {
        try start { self[reason] -= 1 }
        self[reason] += 1
    }

    private var isWanted: Bool { counts.values.contains { $0 > 0 } }

    private func settle() {
        let held = isWanted
        guard held != isHeld else { return }
        isHeld = held
        for body in observers { body(held) }
    }
}
