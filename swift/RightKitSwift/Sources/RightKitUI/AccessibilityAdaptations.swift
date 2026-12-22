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
