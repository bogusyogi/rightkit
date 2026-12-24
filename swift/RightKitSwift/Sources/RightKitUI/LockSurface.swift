import SwiftUI

/// What stands over an app's content.
enum LockSurface: Equatable {
    case content
    case lockScreen
    case privacyCover

    static func over(locked: Bool, covered: Bool) -> LockSurface {
        locked ? .lockScreen : covered ? .privacyCover : .content
    }
}

private struct LockSurfaceModifier<Screen: View, Cover: View>: ViewModifier {
    let locked: Bool
    let covers: @MainActor (_ sceneActive: Bool) -> Bool
    let animation: Animation?
    let screen: () -> Screen
    let cover: () -> Cover
    @Environment(\.scenePhase) private var phase

    func body(content: Content) -> some View {
        let surface = LockSurface.over(locked: locked, covered: covers(phase == .active))
        content
            .accessibilityHidden(surface != .content)
            .overlay {
                switch surface {
                case .lockScreen: screen().accessibilityAddTraits(.isModal)
                case .privacyCover: cover().accessibilityHidden(true)
                case .content: EmptyView()
                }
            }
            .animation(animation, value: locked)
    }
}

extension View {
    /// Puts the host's lock screen over the content while `locked`, and otherwise its privacy cover while
    /// `covers` says so. Content under either is hidden from accessibility. `animation` runs when the lock changes.
    public func lockSurface<Screen: View, Cover: View>(
        locked: Bool, covers: @escaping @MainActor (_ sceneActive: Bool) -> Bool, animation: Animation?,
        @ViewBuilder screen: @escaping () -> Screen, @ViewBuilder cover: @escaping () -> Cover
    ) -> some View {
        modifier(LockSurfaceModifier(locked: locked, covers: covers, animation: animation, screen: screen, cover: cover))
    }
}
