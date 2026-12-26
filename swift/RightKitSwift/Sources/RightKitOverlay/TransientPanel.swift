#if os(macOS)
import AppKit

/// Where a pop-up sits under the pointer.
public enum RightKitPointerPlacement {
    /// A square of side `side` centred on `pointer`, kept inside `frame`.
    public static func centred(on pointer: CGPoint, side: CGFloat, within frame: CGRect?) -> CGPoint {
        var origin = CGPoint(x: pointer.x - side / 2, y: pointer.y - side / 2)
        if let frame {
            origin.x = min(max(origin.x, frame.minX), frame.maxX - side)
            origin.y = min(max(origin.y, frame.minY), frame.maxY - side)
        }
        return origin
    }

    /// An event's point, measured down from the top of the first screen, as a screen point.
    public static func screenPoint(eventPoint: CGPoint, primaryHeight: CGFloat) -> CGPoint {
        CGPoint(x: eventPoint.x, y: primaryHeight - eventPoint.y)
    }

    /// `centred` on the pointer of an event, inside the visible part of the screen it is on.
    @MainActor
    public static func centred(onEventPoint point: CGPoint, side: CGFloat) -> CGPoint {
        let pointer = screenPoint(eventPoint: point, primaryHeight: NSScreen.screens.first?.frame.height ?? 0)
        let screen = RightKitDisplayLookup.screen(at: pointer) ?? NSScreen.main
        return centred(on: pointer, side: side, within: screen?.visibleFrame)
    }

    /// Centred `gap` below `pointer`, or above it when there is no room, `inset` from the side edges.
    public static func below(_ pointer: CGPoint, size: CGSize, gap: CGFloat, inset: CGFloat,
                             within frame: CGRect?) -> CGPoint {
        var origin = CGPoint(x: pointer.x - size.width / 2, y: pointer.y - size.height - gap)
        if let frame {
            if origin.y < frame.minY { origin.y = pointer.y + gap }
            origin.x = min(max(origin.x, frame.minX + inset), frame.maxX - size.width - inset)
        }
        return origin
    }
}

/// A click-through preview under the pointer. The one panel is reused, and only the item that opened it
/// closes it, so leaving one item after entering the next does nothing.
@MainActor
public final class RightKitPointerPreview<ID: Equatable> {
    private let gap: CGFloat
    private let inset: CGFloat
    private var panel: RightKitOverlayPanel?
    private var shown: ID?

    /// `gap` is the distance from the pointer, `inset` the least distance from the screen's side edges.
    public init(gap: CGFloat, inset: CGFloat) {
        self.gap = gap
        self.inset = inset
    }

    /// Shows `content` at its fitting size.
    public func show(_ id: ID, content: NSView, hiddenFromCapture: Bool) {
        shown = id
        let size = content.fittingSize
        content.frame = NSRect(origin: .zero, size: size)
        let panel = self.panel ?? RightKitOverlayPanel(
            contentRect: .zero, configuration: RightKitOverlayPanelConfiguration(
                collectionBehavior: RightKitOverlayPanelConfiguration.transientFullScreenAuxiliary,
                hasShadow: true, startsClickThrough: true, hidesOnDeactivate: true))
        self.panel = panel
        panel.excludesFromCapture = hiddenFromCapture
        panel.contentView = content
        let mouse = NSEvent.mouseLocation
        let screen = RightKitDisplayLookup.screen(at: mouse, containment: .mouseInRect) ?? NSScreen.main
        let origin = RightKitPointerPlacement.below(mouse, size: size, gap: gap, inset: inset,
                                                    within: screen?.visibleFrame)
        panel.setFrame(NSRect(origin: origin, size: size), display: true)
        panel.orderFrontRegardless()
    }

    /// With no `id`, hides whatever is shown.
    public func hide(_ id: ID? = nil) {
        if let id, shown != id { return }
        shown = nil
        panel?.orderOut(nil)
    }
}

/// One panel at a time that closes on a click elsewhere, on Escape, or after `idleSeconds`.
@MainActor
public final class RightKitTransientPanel {
    private let idleSeconds: TimeInterval
    private let fadeSeconds: TimeInterval
    private var panel: RightKitOverlayPanel?
    private var fadeOut: (() -> Void)?
    private var globalMonitor: Any?
    private var keyMonitor: Any?
    private var idleTimer: Timer?
    private var fading: RightKitOverlayPanel?
    private var fadeTimer: Timer?

    /// Runs on every close, including one with nothing shown.
    public var onClose: (() -> Void)?

    public init(idleSeconds: TimeInterval, fadeSeconds: TimeInterval) {
        self.idleSeconds = idleSeconds
        self.fadeSeconds = fadeSeconds
    }

    /// Orders `panel` front. `fadeOut` starts the content's closing animation.
    public func present(_ panel: RightKitOverlayPanel, fadeOut: @escaping () -> Void) {
        close(animated: false)
        panel.orderFrontRegardless()
        self.panel = panel
        self.fadeOut = fadeOut

        globalMonitor = NSEvent.addGlobalMonitorForEvents(
            matching: [.leftMouseDown, .rightMouseDown, .otherMouseDown]) { [weak self] _ in
            MainActor.assumeIsolated { self?.close() }
        }
        keyMonitor = NSEvent.addGlobalMonitorForEvents(matching: [.keyDown]) { [weak self] event in
            if event.keyCode == 53 { MainActor.assumeIsolated { self?.close() } }
        }
        restartIdle()
    }

    public func restartIdle() {
        idleTimer?.invalidate()
        idleTimer = Timer.scheduledTimer(withTimeInterval: idleSeconds, repeats: false) { [weak self] _ in
            MainActor.assumeIsolated { self?.close() }
        }
    }

    public func close(animated: Bool = true) {
        idleTimer?.invalidate()
        idleTimer = nil
        if let globalMonitor { NSEvent.removeMonitor(globalMonitor) }
        if let keyMonitor { NSEvent.removeMonitor(keyMonitor) }
        globalMonitor = nil
        keyMonitor = nil
        finishFade()
        let closing = panel
        let closingFade = fadeOut
        panel = nil
        fadeOut = nil
        onClose?()
        guard let closing else { return }
        guard animated, let closingFade else {
            closing.orderOut(nil)
            return
        }
        closing.setClickThrough(true)
        closingFade()
        fading = closing
        fadeTimer = Timer.scheduledTimer(withTimeInterval: fadeSeconds, repeats: false) { [weak self] _ in
            MainActor.assumeIsolated { self?.finishFade() }
        }
    }

    private func finishFade() {
        fadeTimer?.invalidate()
        fadeTimer = nil
        fading?.orderOut(nil)
        fading = nil
    }
}
#endif
