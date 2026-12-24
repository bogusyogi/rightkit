#if os(macOS)
import AppKit

public enum RightKitFrontmostApp {
    /// The app in front, nil when it is this one.
    @MainActor
    public static var other: NSRunningApplication? {
        let frontmost = NSWorkspace.shared.frontmostApplication
        return frontmost?.processIdentifier == ProcessInfo.processInfo.processIdentifier ? nil : frontmost
    }
}

extension RightKitOverlayPanel {
    /// Fills the panel with `view`, resized with it, and puts `others` over it at their own size.
    public func fill(with view: NSView, _ others: NSView...) {
        let container = NSView(frame: contentRect(forFrameRect: frame))
        view.frame = container.bounds
        view.autoresizingMask = [.width, .height]
        for view in [view] + others { container.addSubview(view) }
        contentView = container
    }
}

/// A strip summoned over an edge of the pointer's display. It takes the keyboard while it is up and
/// closes on a click outside it, when it loses the keyboard, when another app comes forward and when the
/// screen locks. Its panel is larger than the strip and lets the pointer through everywhere else.
@MainActor
public final class RightKitSummonedStrip {
    public struct Handlers {
        /// Builds the panel's content, once.
        public var fill: @MainActor (RightKitOverlayPanel) -> Void
        /// True when the key was used.
        public var key: @MainActor (NSEvent) -> Bool
        public var tick: @MainActor () -> Void
        /// Starts the closing animation.
        public var closed: @MainActor () -> Void

        public init(fill: @escaping @MainActor (RightKitOverlayPanel) -> Void, key: @escaping @MainActor (NSEvent) -> Bool,
                    tick: @escaping @MainActor () -> Void, closed: @escaping @MainActor () -> Void) {
            self.fill = fill
            self.key = key
            self.tick = tick
            self.closed = closed
        }
    }

    public var handlers: Handlers?
    public private(set) var isOpen = false
    /// The app that was in front when the strip opened.
    public private(set) var previousApp: NSRunningApplication?
    public private(set) var screen: NSScreen?
    public private(set) var panel: RightKitOverlayPanel?
    public private(set) var stripRect = NSRect.zero

    private let tickEvery: TimeInterval
    private let monitors = RightKitStripMonitors()
    private let retirement: RightKitStripRetirement
    private weak var sibling: NSWindow?

    /// `closingSeconds` is how long the panel stays for the closing animation.
    public init(tickEvery: TimeInterval, closingSeconds: TimeInterval) {
        self.tickEvery = tickEvery
        retirement = RightKitStripRetirement(delay: closingSeconds)
    }

    /// Opens on the display at `pointer`, with nothing shown yet. False when there is no display or
    /// the strip is already open.
    public func begin(at pointer: NSPoint) -> Bool {
        guard !isOpen else { return false }
        retirement.cancel()
        previousApp = RightKitFrontmostApp.other
        screen = RightKitDisplayLookup.screen(at: pointer) ?? NSScreen.main
        guard screen != nil else { return false }
        isOpen = true
        return true
    }

    /// Puts the panel up, under `sibling` when there is one. `layout` runs before it is ordered in and
    /// calls `place`; `shown` once it has the keyboard.
    public func show(below sibling: NSWindow?, hiddenFromCapture: Bool, layout: () -> Void, shown: () -> Void) {
        let panel = self.panel ?? makePanel()
        self.panel = panel
        self.sibling = sibling
        panel.allowsKey = true
        panel.excludesFromCapture = hiddenFromCapture
        layout()
        panel.orderFrontRegardless()
        if let sibling { panel.order(.below, relativeTo: sibling.windowNumber) }
        panel.makeKey()
        shown()
        watch()
    }

    public func place(panelFrame: NSRect, stripRect: NSRect) {
        self.stripRect = stripRect
        if let panel, panel.frame != panelFrame { panel.setFrame(panelFrame, display: true) }
        passThrough()
    }

    public func close() {
        guard isOpen else { return }
        isOpen = false
        monitors.remove()
        handlers?.closed()
        retirement.retire(panel, below: sibling) { [weak self] in self?.isOpen == false }
    }

    public func closeUnlessInside(_ point: NSPoint) {
        if !stripRect.contains(point) { close() }
    }

    public func focus(_ view: NSView) {
        guard let panel, panel.firstResponder !== view else { return }
        panel.makeFirstResponder(view)
    }

    public func announce(_ text: String) {
        guard !text.isEmpty, let panel else { return }
        NSAccessibility.post(element: panel, notification: .announcementRequested,
                             userInfo: [.announcement: text,
                                        .priority: NSAccessibilityPriorityLevel.high.rawValue])
    }

    private func makePanel() -> RightKitOverlayPanel {
        let panel = RightKitOverlayPanel(
            contentRect: NSRect(x: 0, y: 0, width: 400, height: 300),
            configuration: RightKitOverlayPanelConfiguration(
                collectionBehavior: RightKitOverlayPanelConfiguration.stationaryFullScreenAuxiliary,
                canBecomeKey: true, becomesKeyOnlyIfNeeded: false, isMovable: false))
        panel.acceptsMouseMovedEvents = true
        handlers?.fill(panel)
        panel.onResignKey = { [weak self] in self?.close() }
        return panel
    }

    private func watch() {
        monitors.install(tickEvery: tickEvery, RightKitStripMonitors.Handlers(
            key: { [weak self] event in
                guard let self, self.isOpen, self.panel?.isKeyWindow == true else { return false }
                return self.handlers?.key(event) ?? false
            },
            mouseDownOutside: { [weak self] in self?.closeUnlessInside(NSEvent.mouseLocation) },
            pointerMoved: { [weak self] in self?.passThrough() },
            left: { [weak self] in self?.close() },
            tick: { [weak self] in
                guard let self, self.isOpen else { return }
                self.handlers?.tick()
            }))
    }

    private func passThrough() {
        guard isOpen, let panel else { return }
        panel.setClickThrough(!stripRect.contains(NSEvent.mouseLocation))
    }
}

/// A click-through panel that belongs to a strip and stays for its closing animation.
@MainActor
public final class RightKitStripCompanion {
    private let retirement: RightKitStripRetirement
    private let fill: @MainActor (RightKitOverlayPanel) -> Void
    private var panel: RightKitOverlayPanel?
    private var isShown = false

    /// `fill` builds the panel's content, once.
    public init(closingSeconds: TimeInterval, fill: @escaping @MainActor (RightKitOverlayPanel) -> Void) {
        retirement = RightKitStripRetirement(delay: closingSeconds)
        self.fill = fill
    }

    public func show(frame: NSRect, hiddenFromCapture: Bool) {
        let panel = self.panel ?? makePanel()
        self.panel = panel
        if panel.frame != frame { panel.setFrame(frame, display: true) }
        panel.excludesFromCapture = hiddenFromCapture
        panel.orderFrontRegardless()
        isShown = true
    }

    public func hide() {
        isShown = false
        retirement.retire(panel, below: nil) { [weak self] in self?.isShown == false }
    }

    private func makePanel() -> RightKitOverlayPanel {
        let panel = RightKitOverlayPanel(
            contentRect: NSRect(x: 0, y: 0, width: 400, height: 300),
            configuration: RightKitOverlayPanelConfiguration(
                collectionBehavior: RightKitOverlayPanelConfiguration.stationaryFullScreenAuxiliary,
                startsClickThrough: true))
        fill(panel)
        return panel
    }
}
#endif
