#if os(macOS)
import AppKit
import SwiftUI

/// An overlay panel that tells a click from a drag. A drag starts on the grip, or anywhere with
/// Option held.
@MainActor
open class RightKitGripPanel: RightKitOverlayPanel {
    public var contextMenuProvider: (() -> NSMenu?)?
    /// A press that did not become a drag. Points are in window coordinates.
    public var onClick: ((CGPoint) -> Void)?
    /// Takes the pressed screen point of a grip drag, nil for an Option-drag.
    public var onDragStart: ((CGPoint?) -> Void)?
    public var allowsOptionDrag: () -> Bool = { true }
    public var onDrag: ((CGFloat, CGFloat) -> Void)?
    public var onDragEnd: (() -> Void)?

    /// Whether a press at a window point is on the grip.
    public var startsDrag: ((CGPoint) -> Bool)?

    private let dragThreshold: CGFloat
    private let keepsOffscreen: Bool

    private func handlePress(_ event: NSEvent) -> Bool {
        guard event.type == .leftMouseDown else { return false }
        guard let view = contentView, view.hitTest(event.locationInWindow) != nil else {
            return false
        }
        let optionDrag = event.modifierFlags.contains(.option) && allowsOptionDrag()
        let onGrip = !optionDrag && startsDrag?(event.locationInWindow) == true
        guard optionDrag || onGrip, onDrag != nil else {
            onClick?(event.locationInWindow)
            return true
        }
        if onGrip {
            trackPressOrDrag(from: event)
            return true
        }
        onDragStart?(nil)
        trackOptionDrag()
        return true
    }

    private func trackPressOrDrag(from press: NSEvent) {
        let pressed = convertPoint(toScreen: press.locationInWindow)
        var dx: CGFloat = 0
        var dy: CGFloat = 0
        var dragging = false
        while let event = nextEvent(matching: [.leftMouseDragged, .leftMouseUp]) {
            switch event.type {
            case .leftMouseDragged:
                if dragging {
                    onDrag?(event.deltaX, event.deltaY)
                    continue
                }
                dx += event.deltaX
                dy += event.deltaY
                guard hypot(dx, dy) > dragThreshold else { continue }
                dragging = true
                onDragStart?(pressed)
                onDrag?(dx, dy)
            case .leftMouseUp:
                if dragging {
                    onDragEnd?()
                } else {
                    onClick?(press.locationInWindow)
                }
                return
            default:
                return
            }
        }
    }

    private func trackOptionDrag() {
        while let event = nextEvent(matching: [.leftMouseDragged, .leftMouseUp]) {
            switch event.type {
            case .leftMouseDragged:
                onDrag?(event.deltaX, event.deltaY)
            case .leftMouseUp:
                onDragEnd?()
                return
            default:
                return
            }
        }
    }

    /// `keepsOffscreen` leaves a frame that lies on no screen where it was put.
    public init(contentRect: NSRect, kind: RightKitOverlayKind, configuration: RightKitOverlayPanelConfiguration,
                dragThreshold: CGFloat = 3, keepsOffscreen: Bool = false) {
        self.dragThreshold = dragThreshold
        self.keepsOffscreen = keepsOffscreen
        super.init(contentRect: contentRect, kind: kind, configuration: configuration)
        eventFilter = { [weak self] event in
            guard event.type == .rightMouseDown,
                  let self,
                  let menu = self.contextMenuProvider?(),
                  let view = self.contentView,
                  view.hitTest(event.locationInWindow) != nil
            else { return false }
            NSMenu.popUpContextMenu(menu, with: event, for: view)
            return true
        }
        unhandledMouseEvent = { [weak self] event in self?.handlePress(event) ?? false }
    }

    open override func constrainFrameRect(_ frameRect: NSRect, to screen: NSScreen?) -> NSRect {
        if keepsOffscreen { return frameRect }
        return super.constrainFrameRect(frameRect, to: screen)
    }
}

/// Hosts a SwiftUI view that takes the mouse, the context menu and dropped files only in given
/// rectangles.
open class RightKitRegionHostingView<Content: View>: NSHostingView<Content> {
    /// Where the view takes the mouse, measured from its top left corner. Everything else falls through.
    public var interactiveRects: [CGRect] = []

    open override func hitTest(_ point: NSPoint) -> NSView? {
        let local = convert(point, from: superview)
        guard interactiveRects.contains(where: { $0.contains(local) }) else { return nil }
        return super.hitTest(point)
    }

    /// Takes the mouse in `rects`, and lets `panel` take it only while the pointer is in one of them.
    public func take(_ rects: [CGRect], in panel: RightKitOverlayPanel?) {
        interactiveRects = rects
        guard let panel else { return }
        let regions = RightKitOverlayHitRegions(rects, origin: .topLeft)
        panel.setClickThrough(regions.ignoresMouseEvents(at: panel.pointerFromTopLeft) ?? true)
    }

    /// Where files may be dropped. Register for `.fileURL` as well.
    public var dropRect: CGRect?
    public var onDropTargeted: ((Bool) -> Void)?
    public var onDropFiles: (([URL]) -> Bool)?
    private var dropIsOver = false

    private func dropURLs(_ sender: NSDraggingInfo) -> [URL] {
        let objects = sender.draggingPasteboard.readObjects(
            forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true])
        return (objects as? [URL]) ?? []
    }

    private func dropOperation(_ sender: NSDraggingInfo) -> NSDragOperation {
        let point = convert(sender.draggingLocation, from: nil)
        let inside = dropRect?.contains(point) == true && !dropURLs(sender).isEmpty
        if inside != dropIsOver {
            dropIsOver = inside
            onDropTargeted?(inside)
        }
        return inside ? .copy : []
    }

    open override func draggingEntered(_ sender: NSDraggingInfo) -> NSDragOperation { dropOperation(sender) }

    open override func draggingUpdated(_ sender: NSDraggingInfo) -> NSDragOperation { dropOperation(sender) }

    open override func draggingExited(_ sender: NSDraggingInfo?) {
        if dropIsOver {
            dropIsOver = false
            onDropTargeted?(false)
        }
    }

    open override func prepareForDragOperation(_ sender: NSDraggingInfo) -> Bool {
        dropOperation(sender) != []
    }

    open override func performDragOperation(_ sender: NSDraggingInfo) -> Bool {
        let accepted = dropOperation(sender) != []
        let urls = dropURLs(sender)
        dropIsOver = false
        onDropTargeted?(false)
        return accepted ? (onDropFiles?(urls) ?? false) : false
    }

    open override func menu(for event: NSEvent) -> NSMenu? {
        let local = convert(event.locationInWindow, from: nil)
        guard interactiveRects.contains(where: { $0.contains(local) }) else { return nil }
        return menu
    }
}
#endif
