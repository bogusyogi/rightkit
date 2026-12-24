import SwiftUI

private struct FirstActiveTask: ViewModifier {
    let action: @MainActor () async -> Void
    @Environment(\.scenePhase) private var phase
    @State private var ran = false

    func body(content: Content) -> some View {
        content.task(id: phase) {
            guard phase == .active, !ran else { return }
            ran = true
            await action()
        }
    }
}

extension View {
    /// Runs `action` once for this view, the first time the scene is active.
    public func firstActiveTask(_ action: @escaping @MainActor () async -> Void) -> some View {
        modifier(FirstActiveTask(action: action))
    }
}
