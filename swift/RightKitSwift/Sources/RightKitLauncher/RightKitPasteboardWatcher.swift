#if os(macOS)
import AppKit
import CoreGraphics

/// Polls a pasteboard for changes, slower while no input has arrived for `idleAfter`.
@MainActor
public final class RightKitPasteboardWatcher {
    private let interval: TimeInterval
    private let idleInterval: TimeInterval
    private let idleAfter: TimeInterval
    private let pasteboard: NSPasteboard
    private var timer: Timer?
    private var isIdle = false
    private var lastChangeCount = -1

    /// False while the host cannot take a change; the change is then offered again later.
    public var isReady: () -> Bool = { true }
    /// False to skip this change for good.
    public var isAccepting: () -> Bool = { true }
    public var onChange: ((NSPasteboard) -> Void)?

    public init(interval: TimeInterval, idleInterval: TimeInterval, idleAfter: TimeInterval,
                pasteboard: NSPasteboard = .general) {
        self.interval = interval
        self.idleInterval = idleInterval
        self.idleAfter = idleAfter
        self.pasteboard = pasteboard
    }

    public func start() {
        lastChangeCount = pasteboard.changeCount
        schedule(idle: false)
    }

    public func stop() {
        timer?.invalidate()
        timer = nil
    }

    /// Takes the current pasteboard as already seen.
    public func noteOwnWrite() {
        lastChangeCount = pasteboard.changeCount
    }

    private func schedule(idle: Bool) {
        timer?.invalidate()
        isIdle = idle
        let next = Timer(timeInterval: idle ? idleInterval : interval, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.poll() }
        }
        next.tolerance = idle ? 0.5 : 0.05
        RunLoop.main.add(next, forMode: .common)
        timer = next
    }

    private static var secondsSinceInput: TimeInterval {
        CGEventSource.secondsSinceLastEventType(.combinedSessionState, eventType: CGEventType(rawValue: ~0)!)
    }

    private func poll() {
        if timer != nil {
            let idle = Self.secondsSinceInput > idleAfter
            if idle != isIdle { schedule(idle: idle) }
        }
        guard isReady() else { return }
        let changed = pasteboard.changeCount
        guard changed != lastChangeCount else { return }
        lastChangeCount = changed
        guard isAccepting() else { return }
        onChange?(pasteboard)
    }
}

/// Where a pasteboard value came from.
@MainActor
public final class RightKitPasteboardSource {
    private let sourceType: NSPasteboard.PasteboardType
    private var names: [String: String] = [:]

    public init(sourceType: NSPasteboard.PasteboardType) {
        self.sourceType = sourceType
    }

    /// The app that marked the pasteboard, otherwise the frontmost app. Nil for the host's own.
    public func app(of pasteboard: NSPasteboard, types: Set<String>) -> (id: String, name: String)? {
        var identifier: String?
        var name: String?
        if types.contains(sourceType.rawValue) {
            let marked = pasteboard.string(forType: sourceType) ?? ""
            identifier = marked.isEmpty ? nil : marked
        } else if let front = NSWorkspace.shared.frontmostApplication {
            identifier = front.bundleIdentifier
            name = front.localizedName
        }
        guard let identifier, !identifier.isEmpty, identifier != Bundle.main.bundleIdentifier else { return nil }
        return (identifier, name ?? displayName(for: identifier))
    }

    private func displayName(for identifier: String) -> String {
        if let cached = names[identifier] { return cached }
        var name = ""
        if let url = NSWorkspace.shared.urlForApplication(withBundleIdentifier: identifier) {
            name = FileManager.default.displayName(atPath: url.path)
            if name.hasSuffix(".app") { name = String(name.dropLast(4)) }
        }
        if name.isEmpty { name = identifier.split(separator: ".").last.map(String.init) ?? identifier }
        names[identifier] = name
        return name
    }
}

@MainActor
public enum RightKitScreenshotSize {
    /// Whether an image of these pixels is the size of a connected screen.
    public static func matchesScreen(width: Int, height: Int) -> Bool {
        NSScreen.screens.contains { screen in
            let pixels = screen.convertRectToBacking(screen.frame).size
            return abs(Int(pixels.width.rounded()) - width) <= 2 && abs(Int(pixels.height.rounded()) - height) <= 2
        }
    }
}
#endif
