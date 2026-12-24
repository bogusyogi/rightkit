import Foundation
#if os(macOS)
import AppKit
#endif

/// Widths already measured. It is emptied when it holds more than 64.
public struct RightKitWidthCache {
    private let limit = 64
    private var widths: [String: CGFloat] = [:]

    public init() {}

    public mutating func width(of text: String, size: CGFloat, measure: () -> CGFloat) -> CGFloat {
        let key = "\(size)|\(text)"
        if let known = widths[key] { return known }
        let width = measure()
        if widths.count > limit { widths.removeAll() }
        widths[key] = width
        return width
    }
}

#if os(macOS)
public enum RightKitTextMetrics {
    /// The rendered width of `text` in `font`, rounded up to a whole point: measures glyphs, not
    /// character count. The host adds its own padding and allowances.
    @MainActor
    public static func width(_ text: String, font: NSFont) -> CGFloat {
        ceil((text as NSString).size(withAttributes: [.font: font]).width)
    }

    /// Whether any line, in its own font, is wider than `maxWidth`.
    @MainActor
    public static func anyWider(than maxWidth: CGFloat, _ lines: [(text: String, font: NSFont)]) -> Bool {
        lines.contains { width($0.text, font: $0.font) > maxWidth }
    }
}
#endif
