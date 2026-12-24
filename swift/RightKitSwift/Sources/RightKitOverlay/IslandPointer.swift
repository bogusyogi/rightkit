#if os(macOS)
import AppKit

/// The parts of an island the pointer can be on.
public enum RightKitIslandArea: Sendable {
    /// Everything that keeps it open.
    case live
    case body
    /// The open card of the hovered cell.
    case hoverCard
    /// The card of a notice that is up.
    case noticeCard
    case handleZone, handle
    case minimizeZone, minimizeButton
    case warningBand
}

/// What the pointer rests on that the island draws differently.
public enum RightKitIslandMark: CaseIterable, Sendable {
    case handle, minimizeZone, minimizeButton, warningBand
}

/// An island a ``RightKitIslandPointer`` reads the pointer for. Points are from the panel's top left.
@MainActor
public protocol RightKitIslandPointerHost: RightKitFoldingOverlayHost {
    /// The pointer and the panel's size; nil with no panel, or while the panel is dragged.
    var pointerOnPanel: (at: CGPoint, panel: CGSize)? { get }
    var ignoresMouse: Bool { get }
    var hoveredCell: Int? { get }
    var showsHoverCards: Bool { get }
    var isCarried: Bool { get }
    var isMinimized: Bool { get set }
    /// The minimised state being tried out, nil when none is.
    var minimizePreview: Bool? { get set }

    func covers(_ area: RightKitIslandArea, _ point: CGPoint) -> Bool
    /// The cell a pointer in the body hovers.
    func hoverCell(at point: CGPoint) -> Int?
    func isMarked(_ mark: RightKitIslandMark) -> Bool
    func mark(_ mark: RightKitIslandMark, _ on: Bool)
    func hover(_ cell: Int?)
    func openFolding()
    func refreshHitAreas()
    func minimizedChanged(_ minimized: Bool)
}

/// Reads the pointer for an island that folds: how often, when it opens and folds, what is hovered
/// and which pointer shape shows.
@MainActor
public final class RightKitIslandPointer {
    public weak var host: (any RightKitIslandPointerHost)?
    private let folding: RightKitFoldingOverlay
    private let cursor: RightKitPushedCursor
    private let grace: RightKitHoverGrace
    private let preview: RightKitDwellPreview
    private let active: TimeInterval
    private let idle: TimeInterval
    private var tracker: RightKitOverlayPointerTracker?

    public init(folding: RightKitFoldingOverlay, cursor: RightKitPushedCursor, hoverGrace: TimeInterval,
                previewDwell: TimeInterval, pollActive: TimeInterval, pollIdle: TimeInterval) {
        self.folding = folding
        self.cursor = cursor
        grace = RightKitHoverGrace(grace: hoverGrace)
        preview = RightKitDwellPreview(dwell: previewDwell)
        active = pollActive
        idle = pollIdle
    }

    public func start() {
        tracker?.stop()
        tracker = RightKitOverlayPointerTracker(pollInterval: active) { [weak self] _ in self?.moved() }
        tracker?.start()
    }

    public func stop() {
        tracker?.stop()
        tracker = nil
    }

    public func cancelHover() { grace.cancel() }

    public func pressMinimize() {
        preview.press()
        guard let host else { return }
        let wanted = !host.isMinimized
        host.isMinimized = wanted
        host.minimizePreview = nil
        host.minimizedChanged(wanted)
        host.refreshHitAreas()
    }

    private var isAtRest: Bool {
        guard let host else { return true }
        return host.hoveredCell == nil && !folding.isFolding && !grace.isDropping && cursor.shown == nil
            && !RightKitIslandMark.allCases.contains(where: { host.isMarked($0) })
            && host.minimizePreview == nil
    }

    public func moved() {
        guard let host, let pointer = host.pointerOnPanel else { return }
        let (local, size) = pointer
        let isOutside = !CGRect(origin: .zero, size: size).contains(local)
        if !host.isOpen, isAtRest, isOutside || !host.covers(.live, local) {
            if !host.ignoresMouse { host.refreshHitAreas() }
            tracker?.pollInterval = idle
            return
        }
        tracker?.pollInterval = active
        if host.isOpen, isAtRest, isOutside {
            folding.foldSoon()
            if !host.ignoresMouse { host.refreshHitAreas() }
            return
        }
        var overCard = host.isPointerOverCard
        if !overCard, host.isOpen, host.hoveredCell == nil { overCard = host.covers(.noticeCard, local) }
        if host.covers(.live, local) || overCard { host.openFolding() } else { folding.foldSoon() }

        var target: Int?
        if host.isOpen, host.covers(.body, local) {
            target = host.hoverCell(at: local)
        } else if host.isOpen, let current = host.hoveredCell, host.covers(.hoverCard, local) {
            target = current
        }

        let overHandle = host.isOpen && host.covers(.handleZone, local)
        set(.handle, overHandle)
        let overMinimizeZone = host.isOpen && !host.isCarried && host.covers(.minimizeZone, local)
        let overMinimize = overMinimizeZone && host.covers(.minimizeButton, local)
        set(.minimizeZone, overMinimizeZone)
        set(.minimizeButton, overMinimize)
        preview.hover(overMinimize, isPreviewing: host.minimizePreview != nil) { [weak host] on in
            guard let host else { return }
            host.minimizePreview = on ? !host.isMinimized : nil
            host.refreshHitAreas()
        }
        set(.warningBand, host.isOpen && host.covers(.body, local) && host.covers(.warningBand, local))
        let pointing = (host.isOpen && target != nil) || (overHandle && host.covers(.handle, local)) || overMinimize
        cursor.show(pointing ? .pointingHand : nil)

        grace.move(from: host.hoveredCell,
                   to: host.showsHoverCards && !overMinimize ? target : nil) { [weak host] next in
            host?.hover(next)
        }

        host.refreshHitAreas()
    }

    private func set(_ mark: RightKitIslandMark, _ on: Bool) {
        guard let host, host.isMarked(mark) != on else { return }
        host.mark(mark, on)
    }
}
#endif
