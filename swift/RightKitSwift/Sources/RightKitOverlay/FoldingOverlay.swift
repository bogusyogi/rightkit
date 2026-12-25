#if os(macOS)
import Foundation

public enum RightKitOverlayPresence: Sendable {
    case always, onHover, hidden
}

/// The surface a ``RightKitFoldingOverlay`` opens and folds.
@MainActor
public protocol RightKitFoldingOverlayHost: AnyObject {
    var isOpen: Bool { get }
    /// False until there is a panel to show.
    var hasPanel: Bool { get }
    /// A card that waits for an answer is up. It keeps the overlay open.
    var holdsCard: Bool { get }
    var showsNotice: Bool { get }
    var isNoticeHeld: Bool { get }
    /// The front app fills the display and the overlay gives way to it, even when always open.
    var givesWay: Bool { get }
    var isPointerOverBar: Bool { get }
    var isPointerOverCard: Bool { get }
    /// How long the surface's own turn before a fold takes; the fold waits for it.
    var foldLead: TimeInterval { get }

    func setOpen(_ open: Bool, animated: Bool)
    /// A fold is about to come (true) or was called off (false).
    func setTucked(_ tucked: Bool)
    func setOnScreen(_ onScreen: Bool)
    func givesWayChanged(_ givesWay: Bool)
    func removeNotice()
}

/// When an overlay that folds to a sliver opens, folds and leaves the screen: the pointer with a
/// grace, a timed peek, a notice whose time stops while it is held, and a full-screen app.
@MainActor
public final class RightKitFoldingOverlay {
    public struct Timing: Sendable {
        public var foldAfter: TimeInterval
        /// From the last thing a hidden overlay showed to its fold, and from there off the screen.
        public var hideAfter: TimeInterval
        public var hideSettles: TimeInterval
        /// What a held notice gets at least once it is let go.
        public var leastNotice: TimeInterval
        /// How long past a peek its process can still be focused.
        public var focusGrace: TimeInterval

        public init(foldAfter: TimeInterval, hideAfter: TimeInterval, hideSettles: TimeInterval,
                    leastNotice: TimeInterval, focusGrace: TimeInterval) {
            self.foldAfter = foldAfter
            self.hideAfter = hideAfter
            self.hideSettles = hideSettles
            self.leastNotice = leastNotice
            self.focusGrace = focusGrace
        }
    }

    public weak var host: (any RightKitFoldingOverlayHost)?
    public private(set) var presence = RightKitOverlayPresence.onHover
    public private(set) var hasGivenWay = false

    private let timing: Timing
    private let fold = RightKitPendingAction()
    private let tuck = RightKitPendingAction()
    private let peekEnd = RightKitPendingAction()
    private let hide = RightKitPendingAction()
    private let noticeEnd = RightKitPendingAction()
    private var peekUntil: Date?
    private var noticeLeft: TimeInterval = 0
    private var noticeStarted: Date?
    private var focus: (pid: pid_t, until: Date)?

    public init(timing: Timing) { self.timing = timing }

    public var isFolding: Bool { fold.isPending }

    private var isPeeking: Bool { peekUntil.map { $0 > Date() } ?? false }

    // MARK: Presence

    public func set(_ presence: RightKitOverlayPresence) {
        self.presence = presence
        hide.cancel()
        endPeek()
        switch presence {
        case .always:
            host?.setOnScreen(true)
            cancelFold()
            host?.setOpen(true, animated: true)
        case .onHover:
            host?.setOnScreen(true)
            host?.setOpen(false, animated: true)
        case .hidden:
            host?.setOpen(false, animated: false)
            host?.setOnScreen(false)
        }
    }

    /// Calls off a hide that waits and shows the panel.
    public func stayOnScreen() {
        hide.cancel()
        host?.setOnScreen(true)
    }

    /// Folds a hidden overlay and takes it off the screen, unless it has something to show again.
    public func hideWhenIdle() {
        guard presence == .hidden else { return }
        hide.schedule(after: timing.hideAfter) { [weak self] in
            guard let self, self.mayHide else { return }
            self.host?.setOpen(false, animated: true)
            self.hide.schedule(after: self.timing.hideSettles) { [weak self] in
                guard let self, self.mayHide else { return }
                self.host?.setOnScreen(false)
            }
        }
    }

    private var mayHide: Bool {
        guard let host else { return false }
        return presence == .hidden && !peekEnd.isPending && !host.showsNotice && !host.holdsCard
    }

    public func stop() {
        endPeek()
        fold.cancel()
        tuck.cancel()
    }

    // MARK: Opening and folding

    /// True when the overlay was folded.
    @discardableResult
    public func open() -> Bool {
        cancelFold()
        guard let host else { return false }
        host.setTucked(false)
        guard !host.isOpen else { return false }
        host.setOpen(true, animated: true)
        return true
    }

    /// The pointer is away. Folds after the grace, unless something keeps the overlay open.
    public func foldSoon() {
        guard let host, !host.holdsCard, !isPeeking, host.isOpen, !fold.isPending else { return }
        let overridesAlways = presence == .always && host.givesWay
        guard presence != .always || overridesAlways else { return }
        let lead = host.foldLead
        fold.schedule(after: timing.foldAfter + lead) { [weak self] in
            guard let self, let host = self.host else { return }
            guard self.presence != .always || overridesAlways else {
                self.cancelFold()
                return
            }
            host.setOpen(false, animated: true)
        }
        if lead > 0 {
            tuck.schedule(after: lead) { [weak self] in self?.host?.setTucked(true) }
        } else {
            host.setTucked(true)
        }
    }

    public func cancelFold() {
        fold.cancel()
        tuck.cancel()
        if let host, host.isOpen { host.setTucked(false) }
    }

    /// Reads ``RightKitFoldingOverlayHost/givesWay`` again: folds for a full-screen app unless the
    /// pointer is on the overlay, and opens an always open one when the app has left.
    public func fullScreenChanged() {
        guard let host else { return }
        let givesWay = host.givesWay
        if givesWay != hasGivenWay {
            hasGivenWay = givesWay
            host.givesWayChanged(givesWay)
        }
        if givesWay {
            if host.hasPanel, host.isPointerOverBar || host.isPointerOverCard { return }
            guard !isPeeking else { return }
            cancelFold()
            if host.isOpen { host.setOpen(false, animated: true) }
        } else if presence == .always, !host.isOpen {
            host.setOpen(true, animated: true)
        }
    }

    /// The host no longer lets, or lets again, the overlay give way. Forbidding it calls off a fold.
    public func givingWayChanged(allowed: Bool) {
        if !allowed { cancelFold() }
        fullScreenChanged()
    }

    // MARK: Peeking

    /// Opens for `duration` even when hidden, and offers `pid` to ``takeFocus()`` meanwhile. False
    /// when there is no panel, or it is hidden and is to stay so.
    @discardableResult
    public func peek(for duration: TimeInterval, focusing pid: pid_t? = nil, evenWhenHidden: Bool = true) -> Bool {
        guard let host, host.hasPanel, evenWhenHidden || presence != .hidden else { return false }
        hide.cancel()
        if let pid { focus = (pid, Date().addingTimeInterval(duration + timing.focusGrace)) }
        peekUntil = Date().addingTimeInterval(duration)
        host.setOnScreen(true)
        cancelFold()
        host.setOpen(true, animated: true)
        peekEnd.schedule(after: duration) { [weak self] in self?.peekOver() }
        return true
    }

    /// Ends a peek and folds at once.
    public func dismiss() {
        endPeek()
        host?.setOpen(false, animated: true)
    }

    /// The process the last peek offered, once and while the offer stands.
    public func takeFocus() -> pid_t? {
        defer { focus = nil }
        guard let focus, focus.until > Date() else { return nil }
        return focus.pid
    }

    private func endPeek() {
        peekEnd.cancel()
        peekUntil = nil
    }

    private func peekOver() {
        peekUntil = nil
        guard let host, host.hasPanel, presence != .always || host.givesWay,
              !(host.isNoticeHeld && host.showsNotice),
              presence == .hidden || !host.isPointerOverBar else { return }
        host.setOpen(false, animated: true)
        hideWhenIdle()
    }

    // MARK: Notices

    /// Has `put` put a notice up when there is a panel, then shows it for `duration`. A tool that
    /// already holds notices holds this one too.
    @discardableResult
    public func putNotice(for duration: TimeInterval, heldByTool: () -> Bool, put: () -> Void) -> Bool {
        guard host?.hasPanel == true else { return false }
        put()
        showNotice(for: duration)
        if heldByTool() { holdNotice(true, byTool: true) }
        return true
    }

    /// Opens for a notice the host has just put up, and removes it after `duration`.
    public func showNotice(for duration: TimeInterval) {
        peek(for: duration)
        runNotice(for: duration)
    }

    /// Stops the notice's time while it is held. Another tool that holds it keeps the overlay open too.
    public func holdNotice(_ held: Bool, byTool tool: Bool) {
        guard let host, host.showsNotice, !host.holdsCard else {
            if !held { releasePeek() }
            return
        }
        if held {
            guard let started = noticeStarted else { return }
            noticeEnd.cancel()
            noticeLeft = max(0, noticeLeft - Date().timeIntervalSince(started))
            noticeStarted = nil
            if tool {
                peekEnd.cancel()
                peekUntil = .distantFuture
            }
        } else if noticeStarted == nil {
            let left = max(noticeLeft, timing.leastNotice)
            runNotice(for: left)
            if peekUntil == .distantFuture {
                peek(for: left)
                releasePeek()
            }
        }
    }

    /// The notice is gone, however it went.
    public func noticeEnded() {
        noticeEnd.cancel()
        noticeStarted = nil
        releasePeek()
        hideWhenIdle()
    }

    private func releasePeek() {
        if peekUntil == .distantFuture { peekUntil = nil }
    }

    private func runNotice(for seconds: TimeInterval) {
        noticeLeft = seconds
        noticeStarted = Date()
        noticeEnd.schedule(after: seconds) { [weak self] in self?.host?.removeNotice() }
    }
}
#endif
