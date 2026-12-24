import SwiftUI
#if canImport(AppKit)
import AppKit
#endif

/// Sets the pointer shape, for views that do not import AppKit.
@MainActor
public protocol RightKitPointerCursor: Sendable {
    func pointingHand()
    func reset()
}

private struct NoOpPointerCursor: RightKitPointerCursor {
    func pointingHand() {}
    func reset() {}
}

/// The implementation the app registered. Does nothing until there is one.
@MainActor
public enum RightKitPointerCursorHost {
    public static var current: any RightKitPointerCursor = NoOpPointerCursor()
}

private struct RegisteredPointerCursor: RightKitPointerCursor {
    nonisolated init() {}
    func pointingHand() { RightKitPointerCursorHost.current.pointingHand() }
    func reset() { RightKitPointerCursorHost.current.reset() }
}

private struct PointerCursorKey: EnvironmentKey {
    static var defaultValue: any RightKitPointerCursor { RegisteredPointerCursor() }
}

extension EnvironmentValues {
    public var pointerCursor: any RightKitPointerCursor {
        get { self[PointerCursorKey.self] }
        set { self[PointerCursorKey.self] = newValue }
    }
}

#if canImport(AppKit)
/// The pointer cursor of a Mac host, to register as ``RightKitPointerCursorHost/current``.
public struct RightKitAppKitPointerCursor: RightKitPointerCursor {
    public init() {}
    public func pointingHand() { NSCursor.pointingHand.set() }
    public func reset() { NSCursor.arrow.set() }
}
#endif
