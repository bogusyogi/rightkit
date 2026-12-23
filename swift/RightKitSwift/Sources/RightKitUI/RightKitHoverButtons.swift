#if os(macOS)
import SwiftUI

/// Scales the label while pressed.
public struct RightKitPressScaleButtonStyle: ButtonStyle {
    private let scale: CGFloat
    private let animation: Animation

    public init(scale: CGFloat, animation: Animation) {
        self.scale = scale
        self.animation = animation
    }

    public func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .scaleEffect(configuration.isPressed ? scale : 1)
            .animation(animation, value: configuration.isPressed)
    }
}

/// Every look and motion value of `RightKitHoverIconButton`; the host supplies all of them.
public struct RightKitHoverIconStyle: Sendable {
    public var fontSize: CGFloat
    public var fontWeight: Font.Weight
    /// Side of the glyph box and of the round hit target.
    public var glyphSide, hitSide: CGFloat
    /// Glyph colour while the circle is filled with the tint.
    public var hoverForeground: Color
    public var monochrome: Bool
    public var clipsToCircle: Bool
    /// Animates the symbol swap and dimming; off under Reduce Motion.
    public var crossfade: Animation
    /// nil uses the plain button style.
    public var press: (scale: CGFloat, animation: Animation)?
    /// Wraps the hover change in `withAnimation`.
    public var hoverChangeAnimation: Animation?
    /// Applied as `.animation(_:value:)` on the hover state.
    public var hoverAnimation: Animation?

    public init(
        fontSize: CGFloat, fontWeight: Font.Weight, glyphSide: CGFloat, hitSide: CGFloat,
        hoverForeground: Color, monochrome: Bool, clipsToCircle: Bool, crossfade: Animation,
        press: (scale: CGFloat, animation: Animation)? = nil,
        hoverChangeAnimation: Animation? = nil, hoverAnimation: Animation? = nil
    ) {
        self.fontSize = fontSize
        self.fontWeight = fontWeight
        self.glyphSide = glyphSide
        self.hitSide = hitSide
        self.hoverForeground = hoverForeground
        self.monochrome = monochrome
        self.clipsToCircle = clipsToCircle
        self.crossfade = crossfade
        self.press = press
        self.hoverChangeAnimation = hoverChangeAnimation
        self.hoverAnimation = hoverAnimation
    }
}

/// A round symbol button that fills with its tint under the pointer, also in a window that is not
/// key, with an optional secondary (right-click) action that is also an accessibility action.
public struct RightKitHoverIconButton: View {
    private let symbol, label: String
    private let tint: Color
    private let style: RightKitHoverIconStyle
    private let dimmed: Bool
    private let action: () -> Void
    private var secondary: (name: String, action: () -> Void)?
    @State private var hot = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    public init(
        symbol: String, label: String, tint: Color, style: RightKitHoverIconStyle,
        dimmed: Bool = false, action: @escaping () -> Void
    ) {
        self.symbol = symbol
        self.label = label
        self.tint = tint
        self.style = style
        self.dimmed = dimmed
        self.action = action
    }

    public func secondaryClick(named name: String, _ handler: @escaping () -> Void) -> RightKitHoverIconButton {
        var copy = self
        copy.secondary = (name, handler)
        return copy
    }

    public var body: some View {
        let filled = hot && !dimmed
        let crossfade = reduceMotion ? nil : style.crossfade
        Button(action: action) {
            ZStack {
                Image(systemName: symbol)
                    .id(symbol)
                    .transition(.opacity)
            }
            .animation(crossfade, value: symbol)
            .font(.system(size: style.fontSize, weight: style.fontWeight))
            .symbolRenderingMode(style.monochrome ? .monochrome : nil)
            .frame(width: style.glyphSide, height: style.glyphSide)
            .frame(width: style.hitSide, height: style.hitSide)
            .contentShape(Circle())
        }
        .modifier(PressStyle(press: style.press))
        .foregroundStyle(filled ? style.hoverForeground : tint)
        .background(Circle().fill(filled ? tint : Color.clear))
        .modifier(CircleClip(clips: style.clipsToCircle))
        .opacity(dimmed ? 0.4 : 1)
        .animation(crossfade, value: dimmed)
        .contentShape(Circle())
        .overlay(RightKitHoverRegion(tooltip: label) { inside in
            if let animation = style.hoverChangeAnimation {
                withAnimation(animation) { hot = inside }
            } else {
                hot = inside
            }
        })
        .overlay { if let secondary { RightKitSecondaryClickRegion(action: secondary.action) } }
        .modifier(HoverAnimation(animation: style.hoverAnimation, value: hot))
        .help(label)
        .accessibilityLabel(label)
        .modifier(SecondaryAccessibility(secondary: secondary))
    }

    private struct PressStyle: ViewModifier {
        let press: (scale: CGFloat, animation: Animation)?
        func body(content: Content) -> some View {
            if let press {
                content.buttonStyle(RightKitPressScaleButtonStyle(scale: press.scale, animation: press.animation))
            } else {
                content.buttonStyle(.plain)
            }
        }
    }

    private struct CircleClip: ViewModifier {
        let clips: Bool
        func body(content: Content) -> some View {
            if clips { content.clipShape(Circle()) } else { content }
        }
    }

    private struct HoverAnimation: ViewModifier {
        let animation: Animation?
        let value: Bool
        func body(content: Content) -> some View {
            if let animation { content.animation(animation, value: value) } else { content }
        }
    }

    private struct SecondaryAccessibility: ViewModifier {
        let secondary: (name: String, action: () -> Void)?
        func body(content: Content) -> some View {
            if let secondary {
                content.accessibilityAction(named: Text(secondary.name), secondary.action)
            } else {
                content
            }
        }
    }
}

/// A capsule text button that fills under the pointer, also in a window that is not key.
public struct RightKitHoverTextButton: View {
    private let title, label: String
    private let font: Font
    private let tint, hoverFill: Color
    private let horizontalPadding, height: CGFloat
    private let animation: Animation
    private let action: () -> Void
    @State private var hot = false

    public init(
        title: String, label: String, font: Font, tint: Color, hoverFill: Color,
        horizontalPadding: CGFloat, height: CGFloat, animation: Animation, action: @escaping () -> Void
    ) {
        self.title = title
        self.label = label
        self.font = font
        self.tint = tint
        self.hoverFill = hoverFill
        self.horizontalPadding = horizontalPadding
        self.height = height
        self.animation = animation
        self.action = action
    }

    public var body: some View {
        Button(title, action: action)
            .buttonStyle(.plain)
            .font(font)
            .foregroundStyle(tint)
            .padding(.horizontal, horizontalPadding)
            .frame(height: height)
            .contentShape(Capsule())
            .background(hot ? hoverFill : Color.clear)
            .clipShape(Capsule())
            .overlay(RightKitHoverRegion(tooltip: label) { hot = $0 })
            .animation(animation, value: hot)
            .help(label)
            .accessibilityLabel(label)
    }
}
#endif
