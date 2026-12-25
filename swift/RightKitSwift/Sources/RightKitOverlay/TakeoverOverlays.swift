#if os(macOS)
import AppKit

/// Screen chrome that says something else is driving this computer: a pill at the top with one
/// button, borders around every screen, and Escape as a way out.
@MainActor
public final class RightKitTakeoverOverlay: NSObject {
    private let tint: NSColor
    private let pillSize: NSSize
    private let borderWidth: CGFloat
    private var pill: NSPanel?
    private var message: NSTextField?
    private var button: NSButton?
    private var borders: [NSPanel] = []
    private var escMonitor: Any?
    private var pressed: (() -> Void)?

    public init(tint: NSColor, pillSize: NSSize = NSSize(width: 460, height: 64), borderWidth: CGFloat = 4) {
        self.tint = tint
        self.pillSize = pillSize
        self.borderWidth = borderWidth
    }

    public func showPill(text: String, action: String, onPress: @escaping () -> Void) {
        pressed = onPress
        if let message, let button {
            message.stringValue = text
            button.title = action
            return
        }
        guard let screen = NSScreen.screens.first else { return }
        let size = pillSize
        let origin = NSPoint(x: screen.frame.midX - size.width / 2, y: screen.frame.maxY - size.height - 40)
        let pill = panel(frame: NSRect(origin: origin, size: size), clickThrough: false)
        let box = NSVisualEffectView(frame: NSRect(origin: .zero, size: size))
        box.material = .hudWindow
        box.state = .active
        box.wantsLayer = true
        box.layer?.cornerRadius = size.height / 2
        box.layer?.borderWidth = 2
        box.layer?.borderColor = tint.cgColor
        let label = NSTextField(wrappingLabelWithString: text)
        label.frame = NSRect(x: 22, y: 8, width: size.width - 130, height: size.height - 16)
        label.font = .systemFont(ofSize: 13, weight: .medium)
        label.textColor = .labelColor
        let control = NSButton(title: action, target: self, action: #selector(press(_:)))
        control.frame = NSRect(x: size.width - 100, y: (size.height - 28) / 2, width: 82, height: 28)
        control.bezelStyle = .rounded
        box.addSubview(label)
        box.addSubview(control)
        pill.contentView = box
        pill.orderFrontRegardless()
        self.pill = pill
        self.message = label
        self.button = control
    }

    public func showBorders() {
        guard borders.isEmpty else { return }
        for screen in NSScreen.screens {
            let panel = panel(frame: screen.frame, clickThrough: true)
            let frame = NSRect(origin: .zero, size: screen.frame.size).insetBy(dx: borderWidth / 2, dy: borderWidth / 2)
            let view = NSView(frame: NSRect(origin: .zero, size: screen.frame.size))
            view.wantsLayer = true
            let stroke = CALayer()
            stroke.frame = frame
            stroke.borderWidth = borderWidth
            stroke.borderColor = tint.cgColor
            view.layer?.addSublayer(stroke)
            panel.contentView = view
            panel.orderFrontRegardless()
            borders.append(panel)
        }
    }

    public func hideBorders() {
        borders.forEach { $0.orderOut(nil) }
        borders.removeAll()
    }

    /// Calls `onEscape` for Escape pressed in any other app; nil stops watching.
    public func watchEscape(_ onEscape: (() -> Void)?) {
        if let escMonitor {
            NSEvent.removeMonitor(escMonitor)
            self.escMonitor = nil
        }
        guard let onEscape else { return }
        escMonitor = NSEvent.addGlobalMonitorForEvents(matching: .keyDown) { event in
            if event.keyCode == 53 { onEscape() }
        }
    }

    public func hide() {
        watchEscape(nil)
        pill?.orderOut(nil)
        pill = nil
        message = nil
        button = nil
        pressed = nil
        hideBorders()
    }

    @objc private func press(_ sender: Any?) { pressed?() }

    private func panel(frame: NSRect, clickThrough: Bool) -> NSPanel {
        RightKitOverlayPanel(
            contentRect: frame,
            kind: .notch,
            configuration: RightKitOverlayPanelConfiguration(
                level: .screenSaver,
                collectionBehavior: [.canJoinAllSpaces, .fullScreenAuxiliary, .stationary],
                startsClickThrough: clickThrough))
    }
}

/// Dims every screen except one rectangle, outlines it, and places a card beside it. Escape takes
/// it down, and so does a change of screens. It takes clicks only while the whole card is on one
/// screen.
@MainActor
public final class RightKitSpotlightOverlay {
    private let dim: NSColor
    private let edge: NSColor
    private let margin: CGFloat
    private var panels: [NSPanel] = []
    private var keyMonitors: [Any] = []
    private var screenWatch: (any NSObjectProtocol)?
    /// Called after Escape took the overlay down.
    package var onEscape: (@MainActor () -> Void)?
    /// Called after a change of screens took it down; the owner of the overlay may show it again.
    package var onScreensChange: (@MainActor () -> Void)?

    public init(dim: NSColor, edge: NSColor, margin: CGFloat = 8) {
        self.dim = dim
        self.edge = edge
        self.margin = margin
    }

    /// `rect` is in top-left global coordinates. Returns false when nothing of it is on a screen.
    @discardableResult
    public func show(rect: CGRect, dimming: Bool, card: NSView, cardSize: NSSize) -> Bool {
        hide()
        let screens = NSScreen.screens
        guard let primary = screens.first else { return false }
        let all = screens.dropFirst().reduce(primary.frame) { $0.union($1.frame) }
        let flipped = CGRect(x: rect.minX, y: primary.frame.height - rect.maxY,
                             width: rect.width, height: rect.height)
        let hole = flipped.insetBy(dx: -margin, dy: -margin).intersection(all)
        guard !hole.isNull, hole.width >= 1, hole.height >= 1 else { return false }
        // Nil when the rectangle lies in a gap between screens of different size or offset.
        guard let place = Self.cardFrame(size: cardSize, hole: hole,
                                         screens: screens.map { (frame: $0.frame, visible: $0.visibleFrame) })
        else { return false }
        let blocking = Self.blocks(card: place, visible: screens.map { $0.visibleFrame })

        for band in dimming ? Self.bands(around: hole, in: all) : [] where band.width >= 1 && band.height >= 1 {
            let view = NSView(frame: NSRect(origin: .zero, size: band.size))
            view.wantsLayer = true
            view.layer?.backgroundColor = dim.cgColor
            panels.append(makePanel(band, content: view, clickThrough: !blocking))
        }

        let outline = NSView(frame: NSRect(origin: .zero, size: hole.size))
        outline.wantsLayer = true
        outline.layer?.borderColor = edge.cgColor
        outline.layer?.borderWidth = 2
        outline.layer?.cornerRadius = 6
        if dimming { panels.append(makePanel(hole, content: outline, clickThrough: true)) }

        panels.append(makePanel(place, content: card, clickThrough: false))
        for panel in panels { panel.orderFrontRegardless() }
        watch()
        return true
    }

    public func hide() {
        keyMonitors.forEach { NSEvent.removeMonitor($0) }
        keyMonitors = []
        if let screenWatch { NotificationCenter.default.removeObserver(screenWatch) }
        screenWatch = nil
        for panel in panels { panel.orderOut(nil) }
        panels = []
    }

    /// Escape typed in another app reaches the global monitor (which needs Accessibility trust),
    /// Escape typed in this one the local monitor.
    private func watch() {
        let elsewhere = NSEvent.addGlobalMonitorForEvents(matching: .keyDown) { [weak self] event in
            if event.keyCode == 53 { MainActor.assumeIsolated { self?.escaped() } }
        }
        let here = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
            guard event.keyCode == 53 else { return event }
            MainActor.assumeIsolated { self?.escaped() }
            return nil
        }
        keyMonitors = [elsewhere, here].compactMap { $0 }
        screenWatch = NotificationCenter.default.addObserver(
            forName: NSApplication.didChangeScreenParametersNotification, object: nil, queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated { self?.screensChanged() }
        }
    }

    private func escaped() {
        hide()
        onEscape?()
    }

    private func screensChanged() {
        hide()
        onScreensChange?()
    }

    nonisolated static func bands(around hole: CGRect, in all: CGRect) -> [CGRect] {
        [
            CGRect(x: all.minX, y: hole.maxY, width: all.width, height: all.maxY - hole.maxY),
            CGRect(x: all.minX, y: all.minY, width: all.width, height: hole.minY - all.minY),
            CGRect(x: all.minX, y: hole.minY, width: hole.minX - all.minX, height: hole.height),
            CGRect(x: hole.maxX, y: hole.minY, width: all.maxX - hole.maxX, height: hole.height),
        ]
    }

    /// Below the hole, else above it, inside the visible frame of the screen that holds most of the
    /// hole: the union of the screens has places no screen shows. Nil when no screen holds any of it.
    nonisolated static func cardFrame(size: NSSize, hole: CGRect,
                                      screens: [(frame: CGRect, visible: CGRect)]) -> CGRect? {
        func held(_ frame: CGRect) -> CGFloat {
            let part = frame.intersection(hole)
            return part.isNull ? 0 : part.width * part.height
        }
        guard let screen = screens.max(by: { held($0.frame) < held($1.frame) }), held(screen.frame) > 0
        else { return nil }
        let area = screen.visible
        var y = hole.minY - size.height - 10
        if y < area.minY { y = hole.maxY + 10 }
        y = max(area.minY, min(y, area.maxY - size.height))
        let x = max(area.minX, min(hole.maxX - size.width, area.maxX - size.width))
        return CGRect(origin: CGPoint(x: x, y: y), size: size)
    }

    /// Whether a dim around `card` may take clicks: only when all of the card is on one screen.
    nonisolated static func blocks(card: CGRect, visible: [CGRect]) -> Bool {
        card.width >= 1 && card.height >= 1
            && visible.contains { $0.insetBy(dx: -0.5, dy: -0.5).contains(card) }
    }

    private func makePanel(_ frame: CGRect, content: NSView, clickThrough: Bool) -> NSPanel {
        let panel = RightKitOverlayPanel(
            contentRect: frame,
            kind: .notch,
            configuration: RightKitOverlayPanelConfiguration(
                level: .popUpMenu,
                collectionBehavior: RightKitOverlayPanelConfiguration.stationaryFullScreenAuxiliary
                    .union(.ignoresCycle),
                startsClickThrough: clickThrough))
        panel.contentView = content
        panel.setFrame(frame, display: false)
        return panel
    }
}

extension RightKitOverlayFullScreen {
    /// The frontmost normal window of the app called `name` (its name, bundle id tail or executable;
    /// empty for any app), skipping this process and its bundle. Blocking WindowServer query.
    @MainActor
    public static func frontWindow(ofAppNamed name: String) -> (rect: CGRect, pid: pid_t)? {
        let own = ProcessInfo.processInfo.processIdentifier
        var wanted = name.trimmingCharacters(in: .whitespaces).lowercased()
        if wanted.hasSuffix(".app") { wanted = String(wanted.dropLast(4)) }
        var prefix: (rect: CGRect, pid: pid_t)?
        var names: [Int32: [String]] = [:]
        for record in onScreenWindowRecords() {
            let pid = record.pid, rect = record.bounds
            guard record.layer == 0, pid != own, rect.width >= 40, rect.height >= 40 else { continue }
            if wanted.isEmpty { return (rect, pid) }
            if names[pid] == nil {
                var found = [record.ownerName?.lowercased()]
                if let running = NSRunningApplication(processIdentifier: pid) {
                    if running.bundleIdentifier == Bundle.main.bundleIdentifier { names[pid] = []; continue }
                    found.append(running.localizedName?.lowercased())
                    found.append(running.bundleIdentifier?.split(separator: ".").last.map { String($0).lowercased() })
                    found.append(running.executableURL?.lastPathComponent.lowercased())
                }
                names[pid] = found.compactMap { $0 }.filter { !$0.isEmpty }
            }
            let candidates = names[pid] ?? []
            if candidates.contains(wanted) { return (rect, pid) }
            if prefix == nil, candidates.contains(where: { $0.hasPrefix(wanted) }) { prefix = (rect, pid) }
        }
        return prefix
    }
}
#endif
