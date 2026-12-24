import SwiftUI
#if os(iOS)
import UIKit

/// Posts VoiceOver notifications only while VoiceOver is running.
@MainActor
public enum VoiceOverAnnouncement {
    public static func post(_ message: String) {
        guard UIAccessibility.isVoiceOverRunning else { return }
        UIAccessibility.post(notification: .announcement, argument: message)
    }

    public static func layoutChanged(to element: Any) {
        guard UIAccessibility.isVoiceOverRunning else { return }
        UIAccessibility.post(notification: .layoutChanged, argument: element)
    }

    public static func screenChanged(to element: Any) {
        guard UIAccessibility.isVoiceOverRunning else { return }
        UIAccessibility.post(notification: .screenChanged, argument: element)
    }
}
#endif

/// A press scale that stays still under Reduce Motion.
public struct MotionSafePress: Sendable {
    public let reduceMotion: Bool

    public init(reduceMotion: Bool) {
        self.reduceMotion = reduceMotion
    }

    public func resolvedScale(isPressed: Bool, pressedValue: CGFloat) -> CGFloat {
        reduceMotion ? 1.0 : (isPressed ? pressedValue : 1.0)
    }
}

private struct MotionSafePressKey: EnvironmentKey {
    static let defaultValue = MotionSafePress(reduceMotion: false)
}

extension EnvironmentValues {
    public var motionSafePress: MotionSafePress {
        get { self[MotionSafePressKey.self] }
        set { self[MotionSafePressKey.self] = newValue }
    }
}

private struct MotionSafePressModifier: ViewModifier {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    func body(content: Content) -> some View {
        content.environment(\.motionSafePress, MotionSafePress(reduceMotion: reduceMotion))
    }
}

extension View {
    public func motionSafePressEnvironment() -> some View {
        modifier(MotionSafePressModifier())
    }
}

private struct ComfortReduceMotionKey: EnvironmentKey { static let defaultValue = false }
private struct ComfortReduceTransparencyKey: EnvironmentKey { static let defaultValue = false }

extension EnvironmentValues {
    /// True when the device or the app's own switch asks for less motion.
    public var comfortReduceMotion: Bool {
        get { self[ComfortReduceMotionKey.self] || accessibilityReduceMotion }
        set { self[ComfortReduceMotionKey.self] = newValue }
    }

    /// True when the device or the app's own switch asks for solid surfaces.
    public var comfortReduceTransparency: Bool {
        get { self[ComfortReduceTransparencyKey.self] || accessibilityReduceTransparency }
        set { self[ComfortReduceTransparencyKey.self] = newValue }
    }
}

/// An app's own comfort switches on top of the device's. A switch can ask for more adaptation and never
/// undoes what the device asks for.
public struct ComfortAdaptations: ViewModifier {
    private let reduceMotion: Bool
    private let reduceTransparency: Bool
    private let largerText: Bool

    @Environment(\.accessibilityReduceMotion) private var systemMotion
    @Environment(\.accessibilityReduceTransparency) private var systemTransparency
    @Environment(\.dynamicTypeSize) private var systemSize

    public init(reduceMotion: Bool, reduceTransparency: Bool, largerText: Bool) {
        self.reduceMotion = reduceMotion
        self.reduceTransparency = reduceTransparency
        self.largerText = largerText
    }

    public func body(content: Content) -> some View {
        content
            .environment(\.comfortReduceMotion, reduceMotion || systemMotion)
            .environment(\.comfortReduceTransparency, reduceTransparency || systemTransparency)
            .environment(\.dynamicTypeSize, Self.textSize(system: systemSize, larger: largerText))
    }

    /// Larger text raises a smaller device size to the third extra size and leaves a bigger one alone.
    public nonisolated static func textSize(system: DynamicTypeSize, larger: Bool) -> DynamicTypeSize {
        larger ? max(system, .xxxLarge) : system
    }
}

/// A stored appearance choice: "light", "dark", or anything else to follow the device.
public enum StoredAppearance {
    public static func colorScheme(_ choice: String) -> ColorScheme? {
        switch choice {
        case "dark": return .dark
        case "light": return .light
        default: return nil
        }
    }
}
