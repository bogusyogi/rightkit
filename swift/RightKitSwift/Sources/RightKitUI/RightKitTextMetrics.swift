import Foundation
#if os(macOS)
import AppKit
import SwiftUI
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
    /// The system font a SwiftUI weight names, for measuring outside a view.
    public static func font(size: CGFloat, weight: Font.Weight, monospacedDigits: Bool = false) -> NSFont {
        let weight = systemWeight(weight)
        return monospacedDigits
            ? NSFont.monospacedDigitSystemFont(ofSize: size, weight: weight)
            : NSFont.systemFont(ofSize: size, weight: weight)
    }

    /// The unrounded width of one line of `text`.
    public static func advance(of text: String, size: CGFloat, weight: Font.Weight,
                               monospacedDigits: Bool = false) -> CGFloat {
        let font = font(size: size, weight: weight, monospacedDigits: monospacedDigits)
        return (text as NSString).size(withAttributes: [.font: font]).width
    }

    public static func lineHeight(size: CGFloat, weight: Font.Weight) -> CGFloat {
        let font = font(size: size, weight: weight)
        return ceil(font.ascender - font.descender + font.leading)
    }

    /// The height of `text` wrapped to `width`.
    public static func wrappedHeight(of text: String, size: CGFloat, weight: Font.Weight, width: CGFloat) -> CGFloat {
        (text as NSString).boundingRect(
            with: CGSize(width: width, height: .greatestFiniteMagnitude),
            options: [.usesLineFragmentOrigin, .usesFontLeading],
            attributes: [.font: font(size: size, weight: weight)]
        ).height
    }

    private static func systemWeight(_ weight: Font.Weight) -> NSFont.Weight {
        switch weight {
        case .ultraLight: .ultraLight
        case .thin: .thin
        case .light: .light
        case .medium: .medium
        case .semibold: .semibold
        case .bold: .bold
        case .heavy: .heavy
        case .black: .black
        default: .regular
        }
    }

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
