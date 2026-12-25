#if os(macOS)
import AppKit

/// The one kind of view text a ``RightKitViewReadServer`` may give out: the value of a node whose id
/// has this prefix and suffix, when it is short, equals the node's label and matches `pattern`.
public struct RightKitReadableValue: Sendable {
    public let idPrefix: String
    public let idSuffix: String
    public let maxBytes: Int
    public let pattern: String

    public init(idPrefix: String, idSuffix: String, maxBytes: Int, pattern: String) {
        self.idPrefix = idPrefix
        self.idSuffix = idSuffix
        self.maxBytes = maxBytes
        self.pattern = pattern
    }
}

/// Answers the process that started this one with a picture or the accessibility tree of a window that
/// no display shows. Requests are one byte on standard input: `A` for the tree, `P` for a PNG. A reply
/// is the request byte, the window number and the length as big-endian 32-bit words, then the bytes; the
/// first one, `W`, is empty. A window that reaches a display, a change of displays, a text field in the
/// tree or an unknown request ends the service.
@MainActor
public final class RightKitViewReadServer {
    public enum Refusal: Sendable {
        case noNodes
        case invalidRead
        /// The displays changed, so where the window stands is no longer known to be off them.
        case displayChanged
    }

    /// How putting a window off every display went.
    public enum Placement: Sendable {
        case placed
        /// The frame reached a display, so the window was not ordered.
        case onScreenBefore
        /// Ordering it front brought it onto a display.
        case movedOnScreen
    }

    private static let maxReply = 8 * 1024 * 1024

    private let window: NSWindow
    private let idPrefix: String
    private let readable: RightKitReadableValue
    private let isNode: @MainActor (NSView) -> Bool
    private let refused: @MainActor (Refusal) -> Void
    private let ended: @MainActor () -> Void
    private let input = FileHandle.standardInput
    private var screensWatch: NSObjectProtocol?

    /// `isNode` picks the views that appear in the tree when their id starts with `idPrefix`; other
    /// views only pass their children on. `ended` runs when the service gives up.
    public init(
        window: NSWindow, idPrefix: String, readable: RightKitReadableValue,
        isNode: @escaping @MainActor (NSView) -> Bool, refused: @escaping @MainActor (Refusal) -> Void,
        ended: @escaping @MainActor () -> Void
    ) {
        self.window = window
        self.idPrefix = idPrefix
        self.readable = readable
        self.isNode = isNode
        self.refused = refused
        self.ended = ended
    }

    /// Reads as many bytes as `marker` has from standard input and compares them.
    public static func readMarker(_ marker: Data) -> Bool {
        let data = FileHandle.standardInput.readData(ofLength: marker.count)
        return data.count == marker.count && data == marker
    }

    /// `frame` moved `gap` points past the right edge of the rightmost display.
    public static func offscreen(_ frame: CGRect, gap: CGFloat = 1024) -> CGRect {
        var hidden = frame
        hidden.origin.x = NSScreen.screens.reduce(CGRect.null) { $0.union($1.frame) }.maxX + gap
        return hidden
    }

    public static func isOffscreen(_ window: NSWindow) -> Bool {
        let screens = NSScreen.screens
        return !screens.isEmpty && !window.frame.isEmpty
            && !screens.contains(where: { $0.frame.intersects(window.frame) })
    }

    /// Puts `window` at `frame` and orders it front, checking before and after that no display shows it.
    public static func orderOffscreen(_ window: NSWindow, at frame: CGRect) -> Placement {
        window.setFrame(frame, display: false)
        guard isOffscreen(window) else { return .onScreenBefore }
        window.orderFrontRegardless()
        return isOffscreen(window) ? .placed : .movedOnScreen
    }

    /// Whether a window at `frame` would draw anything on the display at `screen`.
    public nonisolated static func isDrawable(_ frame: CGRect, on screen: CGRect) -> Bool {
        !frame.intersection(screen).isEmpty && frame.width.isFinite && frame.height.isFinite
    }

    /// Names the window to the reader and waits for requests; false when that could not be written.
    public func start() -> Bool {
        window.contentView?.layoutSubtreeIfNeeded()
        window.displayIfNeeded()
        guard respond(0x57, Data()) else { return false }
        screensWatch = NotificationCenter.default.addObserver(
            forName: NSApplication.didChangeScreenParametersNotification, object: nil, queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated {
                self?.refused(.displayChanged)
                self?.ended()
            }
        }
        listen()
        return true
    }

    public func stop() {
        input.readabilityHandler = nil
        if let screensWatch { NotificationCenter.default.removeObserver(screensWatch) }
        screensWatch = nil
    }

    private func listen() {
        Self.readRequest(from: input, server: self)
    }

    nonisolated private static func readRequest(from input: FileHandle, server: RightKitViewReadServer) {
        input.readabilityHandler = { [weak server] handle in
            handle.readabilityHandler = nil
            let request = handle.readData(ofLength: 1)
            Task { @MainActor in server?.receive(request) }
        }
    }

    private func receive(_ data: Data) {
        guard Self.isOffscreen(window), data.count == 1, let op = data.first,
              let view = window.contentView else {
            ended()
            return
        }
        view.layoutSubtreeIfNeeded()
        window.displayIfNeeded()
        let bytes: Data?
        switch op {
        case 0x41:
            bytes = accessibilityData(view)
        case 0x50:
            bytes = accessibilityData(view) == nil ? nil : imageData(view)
        default:
            ended()
            return
        }
        guard let bytes, !bytes.isEmpty, respond(op, bytes) else {
            refused(.invalidRead)
            ended()
            return
        }
        listen()
    }

    private func respond(_ operation: UInt8, _ bytes: Data) -> Bool {
        guard Self.isOffscreen(window), let number = UInt32(exactly: window.windowNumber),
              number > 0, bytes.count <= Self.maxReply else { return false }
        var header = Data([operation])
        for value in [number, UInt32(bytes.count)] {
            var word = value.bigEndian
            withUnsafeBytes(of: &word) { header.append(contentsOf: $0) }
        }
        do {
            let output = FileHandle.standardOutput
            try output.write(contentsOf: header)
            if !bytes.isEmpty { try output.write(contentsOf: bytes) }
            return true
        } catch { return false }
    }

    private func imageData(_ view: NSView) -> Data? {
        let rect = view.bounds
        guard !rect.isEmpty, let bitmap = view.bitmapImageRepForCachingDisplay(in: rect) else {
            return nil
        }
        view.cacheDisplay(in: rect, to: bitmap)
        return bitmap.representation(using: .png, properties: [:])
    }

    private func accessibilityData(_ view: NSView) -> Data? {
        var remaining = 2048
        var visited = Set<ObjectIdentifier>()
        var invalid = false
        @MainActor
        func walk(_ item: Any, depth: Int) -> [[String: Any]] {
            guard !invalid, let element = item as? NSAccessibilityProtocol else { return [] }
            guard depth <= 36, remaining > 0 else {
                invalid = true
                return []
            }
            guard visited.insert(ObjectIdentifier(element as AnyObject)).inserted else { return [] }
            remaining -= 1
            let role = element.accessibilityRole()?.rawValue ?? "unknown"
            if role == "AXTextField" || role == "AXTextArea"
                || element.accessibilitySubrole()?.rawValue == "AXSecureTextField" {
                invalid = true
                return []
            }
            var children: [[String: Any]] = []
            for child in element.accessibilityChildren() ?? [] {
                children += walk(child, depth: depth + 1)
            }
            if let native = item as? NSView {
                for child in native.subviews {
                    children += walk(child, depth: depth + 1)
                }
            }
            guard let native = item as? NSView, native === view || isNode(native),
                  let window = native.window, window === view.window, !native.isHiddenOrHasHiddenAncestor,
                  let id = element.accessibilityIdentifier(), id.hasPrefix(idPrefix) else {
                return children
            }
            let frame = window.convertToScreen(native.convert(native.bounds, to: nil))
            guard frame.width > 0, frame.height > 0 else { return children }
            var node: [String: Any] = [
                "id": id, "identifier": id, "role": role, "nativeRole": role, "name": NSNull(),
                "description": element.accessibilityHelp() ?? "",
                "enabled": element.isAccessibilityEnabled(), "secure": false, "caps": [String](),
                "children": children,
            ]
            if id.hasPrefix(readable.idPrefix), id.hasSuffix(readable.idSuffix),
               let reading = element.accessibilityValue() as? String,
               reading.utf8.count <= readable.maxBytes, element.accessibilityLabel() == reading,
               reading.range(of: readable.pattern, options: .regularExpression) != nil {
                node["name"] = reading
                node["value"] = reading
            }
            if frame.minX.isFinite, frame.minY.isFinite, frame.width.isFinite, frame.height.isFinite {
                node["frame"] = ["x": frame.minX, "y": frame.minY,
                                 "width": frame.width, "height": frame.height]
            }
            return [node]
        }
        let nodes = walk(view, depth: 0)
        guard !invalid, !nodes.isEmpty else {
            refused(.noNodes)
            return nil
        }
        let role = view.accessibilityRole()?.rawValue ?? "unknown"
        let tree: [String: Any] = [
            "id": String(view.window?.windowNumber ?? 0), "role": role, "nativeRole": role,
            "name": NSNull(), "identifier": NSNull(), "description": NSNull(), "caps": [String](),
            "enabled": view.isAccessibilityEnabled(), "secure": false, "children": nodes,
        ]
        return try? JSONSerialization.data(withJSONObject: tree)
    }
}
#endif
