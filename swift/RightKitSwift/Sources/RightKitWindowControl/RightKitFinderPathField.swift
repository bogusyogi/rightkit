#if os(macOS)
import AppKit
import ApplicationServices
import RightKitAccessibility
import RightKitOverlay

/// What the path field says. The host words it.
public struct RightKitFinderPathFieldStrings: Sendable {
    public var placeholder: String
    public var going: String
    public var noSuchFolder: String
    public var couldNotBuildRequest: String
    public var automationDenied: String
    public var finderRefused: String

    public init(placeholder: String, going: String, noSuchFolder: String,
                couldNotBuildRequest: String, automationDenied: String, finderRefused: String) {
        self.placeholder = placeholder
        self.going = going
        self.noSuchFolder = noSuchFolder
        self.couldNotBuildRequest = couldNotBuildRequest
        self.automationDenied = automationDenied
        self.finderRefused = finderRefused
    }
}

/// An editable path bar over the front Finder window: it shows the window's folder and Return sends
/// the window to what was typed.
@MainActor
public final class RightKitFinderPathField: NSObject, NSTextFieldDelegate {
    private nonisolated static let finderID = "com.apple.finder"
    private static let height: CGFloat = 26

    private var panel: PathPanel?
    private let strings: RightKitFinderPathFieldStrings
    private let work: DispatchQueue
    private let field = NSTextField()
    private var observer: RightKitAXObserver?
    private var listener: Task<Void, Never>?
    private var reading = false
    private var readAgain = false
    private var activation: NSObjectProtocol?
    private var running = false
    private var shownPath = ""
    private var going = false
    public var isRunning: Bool { running }

    public init(strings: RightKitFinderPathFieldStrings, queueLabel: String = "rightkit.finderpathfield") {
        self.strings = strings
        self.work = DispatchQueue(label: queueLabel, qos: .userInitiated)
        super.init()
    }

    public func start() {
        guard !running else { return }
        running = true
        activation = NSWorkspace.shared.notificationCenter.addObserver(
            forName: NSWorkspace.didActivateApplicationNotification, object: nil, queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated { self?.frontAppChanged() }
        }
        frontAppChanged()
    }

    public func stop() {
        running = false
        if let activation { NSWorkspace.shared.notificationCenter.removeObserver(activation) }
        activation = nil
        detachObserver()
        panel?.orderOut(nil)
        panel = nil
        shownPath = ""
    }

    private func frontAppChanged() {
        guard running else { return }
        if NSWorkspace.shared.frontmostApplication?.bundleIdentifier == Self.finderID {
            attachObserver()
        }
        refresh()
    }

    private func attachObserver() {
        guard RightKitAXTrust.isTrusted(),
              let finder = NSRunningApplication.runningApplications(withBundleIdentifier: Self.finderID).first
        else { return }
        if let observer, observer.pid == finder.processIdentifier { return }
        detachObserver()
        let fresh = RightKitAXObserver(pid: finder.processIdentifier, notifications: [
            RightKitAXNotifications.windowCreated,
            RightKitAXNotifications.focusedWindowChanged,
            RightKitAXNotifications.windowMoved,
            RightKitAXNotifications.windowResized,
            RightKitAXNotifications.titleChanged,
            RightKitAXNotifications.elementDestroyed,
            kAXMainWindowChangedNotification,
            kAXValueChangedNotification,
        ])
        guard (try? fresh.start()) != nil else { return }
        observer = fresh
        listener = Task { [weak self] in
            for await _ in fresh.events { self?.refresh() }
        }
    }

    private func detachObserver() {
        listener?.cancel()
        listener = nil
        observer?.stop()
        observer = nil
    }

    private func refresh() {
        guard RightKitAXTrust.isTrusted() else { panel?.orderOut(nil); return }
        let finderFront = NSWorkspace.shared.frontmostApplication?.bundleIdentifier == Self.finderID
        guard finderFront else {
            if panel?.isKeyWindow == true { panel?.makeFirstResponder(nil) }
            panel?.orderOut(nil)
            return
        }
        guard !reading else { readAgain = true; return }
        reading = true
        work.async { [weak self] in
            let window = Self.frontFinderWindow()
            let frame = window.flatMap { Self.frame(of: $0) }
            let path = window.flatMap { Self.path(of: $0) }
            DispatchQueue.main.async {
                MainActor.assumeIsolated {
                    self?.apply(hasWindow: window != nil, frame: frame, path: path)
                }
            }
        }
    }

    private func apply(hasWindow: Bool, frame: CGRect?, path: String?) {
        reading = false
        guard running else { return }
        let again = readAgain
        readAgain = false
        defer { if again { refresh() } }
        let editing = panel?.isKeyWindow == true
        guard NSWorkspace.shared.frontmostApplication?.bundleIdentifier == Self.finderID else {
            if editing { panel?.makeFirstResponder(nil) }
            panel?.orderOut(nil)
            return
        }
        guard hasWindow else {
            if !editing { panel?.orderOut(nil) }
            return
        }
        let panel = ensurePanel()
        if let frame { position(panel, over: frame) }
        if !editing, let path, path != shownPath {
            shownPath = path
            field.stringValue = path
            field.textColor = .labelColor
        }
        if !panel.isVisible { panel.orderFront(nil) }
    }

    private func ensurePanel() -> PathPanel {
        if let panel { return panel }
        let panel = PathPanel(contentRect: NSRect(x: 0, y: 0, width: 400, height: Self.height))
        let bar = NSVisualEffectView(frame: panel.contentView?.bounds ?? .zero)
        bar.material = .titlebar
        bar.state = .active
        bar.autoresizingMask = [.width, .height]
        field.frame = bar.bounds.insetBy(dx: 6, dy: 3)
        field.autoresizingMask = [.width, .height]
        field.font = .systemFont(ofSize: 12)
        field.placeholderString = strings.placeholder
        field.isBezeled = true
        field.bezelStyle = .roundedBezel
        field.lineBreakMode = .byTruncatingHead
        field.cell?.isScrollable = true
        field.delegate = self
        bar.addSubview(field)
        panel.contentView = bar
        self.panel = panel
        return panel
    }

    private func position(_ panel: NSPanel, over frame: CGRect) {
        guard let primary = NSScreen.screens.first else { return }
        let width = max(frame.width, 240)
        let topOfWindow = primary.frame.height - frame.minY
        var origin = CGPoint(x: frame.minX, y: topOfWindow)
        if let screen = RightKitDisplayLookup.screen(at: CGPoint(x: origin.x, y: topOfWindow - 1))
            ?? NSScreen.main {
            let ceiling = screen.visibleFrame.maxY - Self.height
            origin.y = min(origin.y, ceiling)
        }
        panel.setFrame(NSRect(x: origin.x, y: origin.y, width: width, height: Self.height), display: true)
    }

    public func control(_ control: NSControl, textView: NSTextView, doCommandBy selector: Selector) -> Bool {
        if selector == #selector(NSResponder.insertNewline(_:)) {
            go(to: field.stringValue)
            return true
        }
        if selector == #selector(NSResponder.cancelOperation(_:)) {
            field.stringValue = shownPath
            field.textColor = .labelColor
            giveFocusBack()
            return true
        }
        return false
    }

    private func giveFocusBack() {
        panel?.makeFirstResponder(nil)
        panel?.resignKey()
        NSRunningApplication.runningApplications(withBundleIdentifier: Self.finderID).first?
            .activate(options: [])
    }

    private func go(to typed: String) {
        guard !going else { return }
        going = true
        field.textColor = .secondaryLabelColor
        field.stringValue = strings.going
        let strings = strings
        work.async { [weak self] in
            let trimmed = typed.trimmingCharacters(in: .whitespacesAndNewlines)
            let expanded = (trimmed as NSString).expandingTildeInPath
            var isDirectory: ObjCBool = false
            guard !trimmed.isEmpty, FileManager.default.fileExists(atPath: expanded, isDirectory: &isDirectory) else {
                DispatchQueue.main.async { MainActor.assumeIsolated { self?.finish(failure: strings.noSuchFolder, typed: typed) } }
                return
            }
            let url = URL(fileURLWithPath: expanded).standardizedFileURL
            let isDir = isDirectory.boolValue
            let folder = isDir ? url : url.deletingLastPathComponent()
            let message = Self.sendFinder(to: folder, select: isDir ? nil : url, strings: strings)
            DispatchQueue.main.async {
                MainActor.assumeIsolated {
                    if let message {
                        self?.finish(failure: message, typed: typed)
                    } else {
                        self?.finish(folder: folder.path)
                    }
                }
            }
        }
    }

    private func finish(folder: String) {
        going = false
        shownPath = folder
        field.stringValue = folder
        field.textColor = .labelColor
        giveFocusBack()
    }

    private func finish(failure message: String, typed: String) {
        going = false
        fail(message)
    }

    private func fail(_ message: String) {
        field.textColor = .systemRed
        field.stringValue = message
        field.selectText(nil)
    }

    private nonisolated static func sendFinder(to folder: URL, select file: URL?,
                                               strings: RightKitFinderPathFieldStrings) -> String? {
        let target = appleScriptString(folder.path)
        var lines = [
            "tell application \"Finder\"",
            "set theFolder to (POSIX file \(target)) as alias",
            "if (count of Finder windows) is 0 then",
            "make new Finder window to theFolder",
            "else",
            "set target of front Finder window to theFolder",
            "end if",
        ]
        if let file {
            lines.append("select (POSIX file \(appleScriptString(file.path)) as alias)")
        }
        lines.append("end tell")
        guard let script = NSAppleScript(source: lines.joined(separator: "\n")) else { return strings.couldNotBuildRequest }
        var error: NSDictionary?
        script.executeAndReturnError(&error)
        guard let error else { return nil }
        let number = error[NSAppleScript.errorNumber] as? Int ?? 0
        if number == -1743 { return strings.automationDenied }
        return (error[NSAppleScript.errorMessage] as? String) ?? strings.finderRefused
    }

    private nonisolated static func appleScriptString(_ text: String) -> String {
        let escaped = text.replacingOccurrences(of: "\\", with: "\\\\")
            .replacingOccurrences(of: "\"", with: "\\\"")
        return "\"\(escaped)\""
    }

    private nonisolated static func frontFinderWindow() -> RightKitAXElement? {
        guard let finder = NSRunningApplication.runningApplications(withBundleIdentifier: finderID).first
        else { return nil }
        let app = RightKitAXElement.application(pid: finder.processIdentifier, messagingTimeout: axTimeout)
        let window = app.focusedWindow ?? app.windows.first
        window?.setMessagingTimeout(axTimeout)
        return window
    }

    private nonisolated static let axTimeout: Float = 0.15

    private nonisolated static func path(of window: RightKitAXElement) -> String? {
        window.setMessagingTimeout(axTimeout)
        guard let text = window.string(kAXDocumentAttribute), !text.isEmpty else { return nil }
        let url = URL(string: text) ?? URL(fileURLWithPath: text)
        return url.isFileURL ? url.standardizedFileURL.path : nil
    }

    private nonisolated static func frame(of window: RightKitAXElement) -> CGRect? {
        window.setMessagingTimeout(axTimeout)
        return window.frame
    }
}

private final class PathPanel: RightKitOverlayPanel {
    init(contentRect: NSRect) {
        super.init(contentRect: contentRect, configuration: RightKitOverlayPanelConfiguration(
            level: .floating,
            collectionBehavior: [.canJoinAllSpaces, .fullScreenAuxiliary],
            canBecomeKey: true,
            becomesKeyOnlyIfNeeded: false,
            hasShadow: true,
            hidesOnDeactivate: false))
    }
}
#endif
