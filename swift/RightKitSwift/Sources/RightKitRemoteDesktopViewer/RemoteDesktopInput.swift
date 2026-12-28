import CoreGraphics
import Foundation

/// Keys are USB HID keyboard-page usage ids, as the session protocol carries them.
public enum RemoteDesktopModifier: UInt16, CaseIterable, Sendable {
    case control = 0xE0, shift = 0xE1, alternate = 0xE2, command = 0xE3, windows = 0xE7
}

public enum RemoteDesktopSpecialKey: UInt16, Sendable {
    case enter = 0x28, escape = 0x29, backspace = 0x2A, tab = 0x2B
    case right = 0x4F, left = 0x50, down = 0x51, up = 0x52
}

public enum RemoteDesktopButton: Hashable, Sendable {
    case left, right
}

/// What the viewer asks the computer to do. Positions are fractions (0...1) of the shown display.
public enum RemoteDesktopInput: Equatable, Sendable {
    case pointer(x: Double, y: Double)
    case button(RemoteDesktopButton, down: Bool, x: Double, y: Double)
    /// Scroll distance in viewer points; positive y moves the content down.
    case scroll(x: Double, y: Double, dx: Double, dy: Double)
    case key(UInt16, down: Bool)
}

/// The key that types a character on a US layout, and whether it needs Shift.
struct RemoteDesktopKeystroke: Equatable {
    let usage: UInt16
    let shift: Bool

    init?(_ character: Character) {
        if let ascii = character.asciiValue, character.isLetter {
            usage = 0x04 + UInt16(ascii | 0x20) - UInt16(UInt8(ascii: "a"))
            shift = character.isUppercase
            return
        }
        let keys: [(UInt16, Character, Character?)] = [
            (0x1E, "1", "!"), (0x1F, "2", "@"), (0x20, "3", "#"), (0x21, "4", "$"), (0x22, "5", "%"),
            (0x23, "6", "^"), (0x24, "7", "&"), (0x25, "8", "*"), (0x26, "9", "("), (0x27, "0", ")"),
            (0x28, "\n", nil), (0x2B, "\t", nil), (0x2C, " ", nil), (0x2D, "-", "_"), (0x2E, "=", "+"),
            (0x2F, "[", "{"), (0x30, "]", "}"), (0x31, "\\", "|"), (0x33, ";", ":"), (0x34, "'", "\""),
            (0x35, "`", "~"), (0x36, ",", "<"), (0x37, ".", ">"), (0x38, "/", "?"),
        ]
        guard let key = keys.first(where: { $0.1 == character || $0.2 == character }) else { return nil }
        usage = key.0
        shift = key.2 == character
    }
}

/// Keys and buttons the viewer is holding down, so every one of them can be let go.
struct RemoteDesktopHeld {
    private(set) var keys: [UInt16] = []
    private(set) var buttons: [RemoteDesktopButton] = []
    private var x = 0.5
    private var y = 0.5

    mutating func track(_ input: RemoteDesktopInput) {
        switch input {
        case let .key(key, down):
            keys.removeAll { $0 == key }
            if down { keys.append(key) }
        case let .button(button, down, atX, atY):
            buttons.removeAll { $0 == button }
            if down { buttons.append(button) }
            (x, y) = (atX, atY)
        case let .pointer(atX, atY), let .scroll(atX, atY, _, _):
            (x, y) = (atX, atY)
        }
    }

    mutating func releaseAll() -> [RemoteDesktopInput] {
        let ups = buttons.reversed().map { RemoteDesktopInput.button($0, down: false, x: x, y: y) }
            + keys.reversed().map { RemoteDesktopInput.key($0, down: false) }
        keys = []
        buttons = []
        return ups
    }
}

/// Where the picture sits in the viewer: aspect fit, then zoom about the centre, then pan.
public struct RemoteDesktopViewport: Equatable, Sendable {
    public static let maximumZoom: CGFloat = 6

    public var content: CGSize = .zero
    public var container: CGSize = .zero
    public private(set) var zoom: CGFloat = 1
    public private(set) var offset: CGSize = .zero

    public init() {}

    public var pictureRect: CGRect {
        guard content.width > 0, content.height > 0 else { return .zero }
        let fit = min(container.width / content.width, container.height / content.height) * zoom
        let size = CGSize(width: content.width * fit, height: content.height * fit)
        return CGRect(x: (container.width - size.width) / 2 + offset.width,
                      y: (container.height - size.height) / 2 + offset.height,
                      width: size.width, height: size.height)
    }

    /// The display position under a viewer point, held inside the display.
    public func normalized(_ point: CGPoint) -> CGPoint? {
        let rect = pictureRect
        guard rect.width > 0, rect.height > 0 else { return nil }
        return CGPoint(x: min(max((point.x - rect.minX) / rect.width, 0), 1),
                       y: min(max((point.y - rect.minY) / rect.height, 0), 1))
    }

    public func point(at normalized: CGPoint) -> CGPoint {
        let rect = pictureRect
        return CGPoint(x: rect.minX + normalized.x * rect.width, y: rect.minY + normalized.y * rect.height)
    }

    /// Zooms by `factor` keeping the picture point under `anchor` still.
    public mutating func zoom(by factor: CGFloat, around anchor: CGPoint) {
        let next = min(max(zoom * factor, 1), Self.maximumZoom)
        let applied = next / zoom
        let centre = CGPoint(x: container.width / 2, y: container.height / 2)
        offset.width = (anchor.x - centre.x) * (1 - applied) + offset.width * applied
        offset.height = (anchor.y - centre.y) * (1 - applied) + offset.height * applied
        zoom = next
        clampOffset()
    }

    public mutating func pan(by delta: CGSize) {
        offset.width += delta.width
        offset.height += delta.height
        clampOffset()
    }

    public mutating func clampOffset() {
        let size = pictureRect.size
        let x = max((size.width - container.width) / 2, 0)
        let y = max((size.height - container.height) / 2, 0)
        offset.width = min(max(offset.width, -x), x)
        offset.height = min(max(offset.height, -y), y)
    }
}
