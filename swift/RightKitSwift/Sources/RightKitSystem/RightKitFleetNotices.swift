import Foundation

/// One of several surfaces, each able to show a notice.
@MainActor
public protocol RightKitNoticeSurface: AnyObject {
    associatedtype Notice
    var canShowCards: Bool { get }
    /// Which notice is up, nil when none is.
    var noticeKey: String? { get }
    /// Answers whether the notice is on screen.
    func showNotice(_ notice: Notice, for duration: TimeInterval) -> Bool
    func removeNotice()
}

/// Notices shown on every surface at once, one at a time. They wait while a card has the place.
@MainActor
public final class RightKitFleetNotices<Surface: RightKitNoticeSurface> {
    private struct Waiting {
        var notice: Surface.Notice
        var duration: TimeInterval
    }

    private let queue: RightKitWaitingNotices<Waiting>
    private let surfaces: @MainActor () -> [Surface]
    private let isHidden: @MainActor () -> Bool
    private let key: @MainActor (Surface.Notice) -> String
    private var waitingCardUp = false
    private var insistingCardUp = false

    /// `key` names a notice for ``withdraw(_:)``. See ``RightKitWaitingNotices`` for `limit` and `delay`.
    public init(limit: Int, delay: TimeInterval, surfaces: @escaping @MainActor () -> [Surface],
                isHidden: @escaping @MainActor () -> Bool,
                key: @escaping @MainActor (Surface.Notice) -> String) {
        queue = RightKitWaitingNotices(limit: limit, delay: delay)
        self.surfaces = surfaces
        self.isHidden = isHidden
        self.key = key
        queue.isFree = { [weak self] in self?.isFree ?? false }
        queue.present = { [weak self] in self?.present($0) ?? false }
    }

    private var isFree: Bool {
        (!waitingCardUp || isHidden()) && !insistingCardUp && surfaces().allSatisfy { $0.noticeKey == nil }
    }

    private func present(_ waiting: Waiting) -> Bool {
        var shown = false
        for surface in surfaces() {
            shown = surface.showNotice(waiting.notice, for: waiting.duration) || shown
        }
        return shown
    }

    /// Shows the notice now or when the place is free. False when no surface can show cards.
    @discardableResult
    public func offer(_ notice: Surface.Notice, for duration: TimeInterval) -> Bool {
        guard surfaces().contains(where: { $0.canShowCards }) else { return false }
        queue.offer(Waiting(notice: notice, duration: duration))
        return true
    }

    /// Shows the notice only when nothing is up and none waits.
    public func showNow(_ notice: Surface.Notice, for duration: TimeInterval) -> Bool {
        queue.showNow(Waiting(notice: notice, duration: duration))
    }

    public func withdraw(_ name: String) {
        queue.withdraw { key($0.notice) == name }
        for surface in surfaces() where surface.noticeKey == name { surface.removeNotice() }
    }

    public func placeFreed() { queue.placeFreed() }

    /// A card that waits while the surfaces are hidden goes up or comes down.
    public func waitingCard(_ isUp: Bool, show: (Surface) -> Void) {
        waitingCardUp = isUp
        for surface in surfaces() { show(surface) }
        if !isUp { placeFreed() }
    }

    /// A card that shows even on hidden surfaces goes up or comes down. False when it was to go up
    /// and no surface took it.
    @discardableResult
    public func insistingCard(_ isUp: Bool, show: (Surface) -> Bool) -> Bool {
        insistingCardUp = isUp
        var shown = false
        for surface in surfaces() {
            shown = show(surface) || shown
        }
        if !isUp { placeFreed() }
        return !isUp || shown
    }
}
