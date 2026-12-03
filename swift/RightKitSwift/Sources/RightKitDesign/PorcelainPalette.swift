import SwiftUI

#if canImport(UIKit) && !os(watchOS)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// The page-body design tokens: the same values as `@rightkit/theme`'s `porcelain.css` and
/// `rightkit-theme`'s `porcelain` module. They describe the body of a window (page, cards, ink, hairline,
/// status colours and the liquid form's gradient stops). They never describe an app shell's chrome: the
/// sidebar, titlebar and the selected row's fuse stay with `RightKitHub` (`HubShell`, `HubSidebar`).
public struct PorcelainPalette: Sendable, Equatable {
    public let page: UInt32
    public let sidebar: UInt32
    public let card: UInt32
    public let ink: UInt32
    public let secondaryInk: UInt32
    public let tertiaryInk: UInt32
    public let hairline: UInt32
    public let hairlineOpacity: Double
    public let success: UInt32
    public let warning: UInt32
    public let warningBackground: UInt32
    /// Highlight, middle and edge of the liquid form at rest.
    public let liquid: [UInt32]
    /// Highlight, middle and edge of the liquid form when a question is waiting.
    public let amber: [UInt32]

    public static let light = PorcelainPalette(
        page: 0xF7F6F2, sidebar: 0xF2F0EA, card: 0xFFFFFF,
        ink: 0x181715, secondaryInk: 0x57534E, tertiaryInk: 0x6F6962,
        hairline: 0x181715, hairlineOpacity: 0.11,
        success: 0x2F6B4F, warning: 0x8A4B08, warningBackground: 0xFBF1DE,
        liquid: [0xFBFAF6, 0xB9D6C8, 0xD9C29B], amber: [0xFFF6E2, 0xE9B872, 0xC2772B]
    )

    public static let dark = PorcelainPalette(
        page: 0x0F0F10, sidebar: 0x141415, card: 0x1A1A1C,
        ink: 0xF3F1EC, secondaryInk: 0xB5B0A8, tertiaryInk: 0x948F87,
        hairline: 0xFFFFFF, hairlineOpacity: 0.11,
        success: 0x7FC4A2, warning: 0xE9B872, warningBackground: 0x2B2217,
        liquid: [0xF3F1EC, 0x6FA892, 0xB4996A], amber: [0xFFF6E2, 0xE9B872, 0xC2772B]
    )

    public static func resolved(_ scheme: ColorScheme) -> PorcelainPalette {
        scheme == .dark ? .dark : .light
    }
}

/// Type and shape values shared by every surface.
public enum PorcelainShape {
    public static let pageTitleSize: CGFloat = 32
    public static let pageTitleTracking: CGFloat = -0.03
    public static let sectionTitleSize: CGFloat = 15
    public static let cardRadius: CGFloat = 16
    public static let buttonRadius: CGFloat = 10
    public static let buttonMinHeight: CGFloat = 44
}

extension Color {
    /// A colour from `0xRRGGBB`.
    public init(porcelainHex hex: UInt32, opacity: Double = 1) {
        self.init(
            .sRGB,
            red: Double((hex >> 16) & 0xFF) / 255,
            green: Double((hex >> 8) & 0xFF) / 255,
            blue: Double(hex & 0xFF) / 255,
            opacity: opacity
        )
    }

    /// A colour that follows the appearance, from two `0xRRGGBB` values.
    public static func porcelain(light: UInt32, dark: UInt32, lightOpacity: Double = 1, darkOpacity: Double = 1) -> Color {
        #if canImport(UIKit) && !os(watchOS)
        return Color(uiColor: UIColor { traits in
            traits.userInterfaceStyle == .dark
                ? UIColor(porcelainHex: dark, opacity: darkOpacity)
                : UIColor(porcelainHex: light, opacity: lightOpacity)
        })
        #elseif canImport(AppKit)
        return Color(nsColor: NSColor(name: nil) { appearance in
            appearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
                ? NSColor(porcelainHex: dark, opacity: darkOpacity)
                : NSColor(porcelainHex: light, opacity: lightOpacity)
        })
        #else
        return Color(porcelainHex: light, opacity: lightOpacity)
        #endif
    }
}

#if canImport(UIKit) && !os(watchOS)
private extension UIColor {
    convenience init(porcelainHex hex: UInt32, opacity: Double) {
        self.init(
            red: CGFloat((hex >> 16) & 0xFF) / 255,
            green: CGFloat((hex >> 8) & 0xFF) / 255,
            blue: CGFloat(hex & 0xFF) / 255,
            alpha: CGFloat(opacity)
        )
    }
}
#elseif canImport(AppKit)
private extension NSColor {
    convenience init(porcelainHex hex: UInt32, opacity: Double) {
        self.init(
            srgbRed: CGFloat((hex >> 16) & 0xFF) / 255,
            green: CGFloat((hex >> 8) & 0xFF) / 255,
            blue: CGFloat(hex & 0xFF) / 255,
            alpha: CGFloat(opacity)
        )
    }
}
#endif

/// The tokens as appearance-following colours.
public enum PorcelainColor {
    private static func pair(_ light: KeyPath<PorcelainPalette, UInt32>, _ dark: KeyPath<PorcelainPalette, UInt32>) -> Color {
        .porcelain(light: PorcelainPalette.light[keyPath: light], dark: PorcelainPalette.dark[keyPath: dark])
    }

    public static let page = pair(\.page, \.page)
    public static let sidebar = pair(\.sidebar, \.sidebar)
    public static let card = pair(\.card, \.card)
    public static let ink = pair(\.ink, \.ink)
    public static let secondaryInk = pair(\.secondaryInk, \.secondaryInk)
    public static let tertiaryInk = pair(\.tertiaryInk, \.tertiaryInk)
    public static let hairline = Color.porcelain(
        light: PorcelainPalette.light.hairline, dark: PorcelainPalette.dark.hairline,
        lightOpacity: PorcelainPalette.light.hairlineOpacity, darkOpacity: PorcelainPalette.dark.hairlineOpacity
    )
    public static let success = pair(\.success, \.success)
    public static let warning = pair(\.warning, \.warning)
    public static let warningBackground = pair(\.warningBackground, \.warningBackground)
}
