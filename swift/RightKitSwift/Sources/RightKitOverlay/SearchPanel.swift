#if os(macOS)
import AppKit
import SwiftUI

/// What a ``RightKitSearchPanel`` asks of its app: the panel itself, where typing goes and what to do
/// around each show and hide.
@MainActor
public protocol RightKitSearchPanelHost: AnyObject {
    associatedtype Content: View

    var searchPanelSize: NSSize { get }
    /// False while something else in the panel owns typing, such as an editor.
    var searchFieldMayFocus: Bool { get }
    func makeSearchPanel() -> (panel: RightKitOverlayPanel, content: NSHostingView<Content>)
    func prepareSearchPanel()
    /// Fills the rows a prewarmed panel draws, then calls `done` on the main thread.
    func warmSearchRows(then done: @escaping () -> Void)
    /// Starts timing a show; the returned closure runs once the panel is up.
    func searchPanelShowStarted() -> () -> Void
    func searchPanelWillShow(previousApp: NSRunningApplication?)
    func searchPanelDidShow()
    func searchPanelWillHide()
    func searchPanelDidHide()
    func appendTypedText(_ text: String)
    func handleSearchKey(_ event: NSEvent) -> Bool
}

/// A summoned search panel: prewarm, show and hide, key monitoring and the keys typed before the field
/// has focus.
@MainActor
public final class RightKitSearchPanel<Host: RightKitSearchPanelHost> {
    public weak var host: Host?
    private let debounce: TimeInterval
    private let fromTop: CGFloat
    private var panel: RightKitOverlayPanel?
    private var content: NSHostingView<Host.Content>?
    private var keyMonitor: Any?
    private var lastToggle: TimeInterval = 0
    private var prewarmed = false
    private var warming = false
    private var pendingKeys = ""

    /// `debounce` is the shortest gap between two toggles from a key; `fromTop` is how far down the
    /// screen's visible height the panel's middle sits.
    public init(debounce: TimeInterval, fromTop: CGFloat) {
        self.debounce = debounce
        self.fromTop = fromTop
    }

    public var fieldHasFocus: Bool {
        (panel?.firstResponder as? NSTextView)?.isFieldEditor == true
    }

    /// Holds text typed before the field has focus.
    public func buffer(_ text: String) {
        pendingKeys += text
    }

    public func prewarm() {
        guard !prewarmed, let host else { return }
        prewarmed = true
        host.prepareSearchPanel()
        _ = ensurePanel()
        host.warmSearchRows { [weak self] in
            MainActor.assumeIsolated { self?.finishWarm() }
        }
    }

    /// Hides and drops the panel; the next prewarm or show builds a new one.
    public func discard() {
        hide()
        panel = nil
        content = nil
        prewarmed = false
        warming = false
    }

    public func toggle() {
        if panel?.isVisible == true, !warming { hide() } else { show() }
    }

    public func toggleFromKey() {
        let now = ProcessInfo.processInfo.systemUptime
        if lastToggle != 0, now - lastToggle < debounce { return }
        lastToggle = now
        toggle()
    }

    /// Shows the panel when the feature is on, then hands `query`, if any, to its field.
    public func open(enabled: Bool, query: String, fill: (String) -> Void) {
        guard enabled else { return }
        show()
        if !query.isEmpty { fill(query) }
    }

    public func show() {
        guard let host else { return }
        let shown = host.searchPanelShowStarted()
        guard let panel = ensurePanel() else { return }
        if warming {
            warming = false
            RightKitPanelPrewarm.finish(panel)
        }
        host.searchPanelWillShow(previousApp: RightKitFrontmostApp.other)
        place(panel)
        pendingKeys = ""
        panel.makeKeyAndOrderFront(nil)
        installKeyMonitor()
        focusSearchField()
        shown()
        DispatchQueue.main.async { [weak self] in
            MainActor.assumeIsolated {
                self?.host?.searchPanelDidShow()
                self?.focusSearchField()
                self?.drainPendingKeys()
            }
        }
    }

    public func hide() {
        host?.searchPanelWillHide()
        removeKeyMonitor()
        host?.searchPanelDidHide()
        panel?.orderOut(nil)
    }

    private func ensurePanel() -> RightKitOverlayPanel? {
        if let panel { return panel }
        guard let host else { return nil }
        let made = host.makeSearchPanel()
        made.panel.contentView = made.content
        made.panel.onResignKey = { [weak self] in self?.hide() }
        content = made.content
        panel = made.panel
        return made.panel
    }

    private func finishWarm() {
        guard prewarmed, let panel, let content, !panel.isVisible else { return }
        warming = true
        RightKitPanelPrewarm.begin(panel, host: content, place: { place($0) }) { [weak self] in self?.endWarm() }
    }

    private func endWarm() {
        guard warming, let panel else { return }
        warming = false
        panel.orderOut(nil)
        RightKitPanelPrewarm.finish(panel)
    }

    private func place(_ panel: NSPanel) {
        guard let host else { return }
        let screen = RightKitDisplayLookup.screen(at: NSEvent.mouseLocation) ?? NSScreen.main
        if let area = screen?.visibleFrame {
            let size = host.searchPanelSize
            panel.setFrameOrigin(NSPoint(x: area.midX - size.width / 2,
                                         y: area.maxY - area.height * fromTop - size.height / 2))
        }
    }

    private func focusSearchField() {
        guard let panel, let content, !fieldHasFocus, host?.searchFieldMayFocus == true else { return }
        func find(_ view: NSView) -> NSTextField? {
            if let field = view as? NSTextField, field.isEditable { return field }
            for sub in view.subviews { if let found = find(sub) { return found } }
            return nil
        }
        if let field = find(content) { panel.makeFirstResponder(field) }
    }

    private func drainPendingKeys() {
        guard !pendingKeys.isEmpty, let host else { return }
        guard fieldHasFocus || host.searchFieldMayFocus else { return }
        let held = pendingKeys
        pendingKeys = ""
        host.appendTypedText(held)
        if let editor = panel?.firstResponder as? NSTextView {
            editor.setSelectedRange(NSRange(location: (editor.string as NSString).length, length: 0))
        }
    }

    private func installKeyMonitor() {
        guard keyMonitor == nil else { return }
        keyMonitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
            guard let self, self.panel?.isKeyWindow == true, let host = self.host else { return event }
            return host.handleSearchKey(event) ? nil : event
        }
    }

    private func removeKeyMonitor() {
        if let keyMonitor { NSEvent.removeMonitor(keyMonitor) }
        keyMonitor = nil
    }
}
#endif
