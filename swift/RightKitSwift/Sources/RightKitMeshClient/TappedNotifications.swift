#if canImport(SwiftUI)
import SwiftUI

/// A change after which something a tapped notification names may now be opened.
enum TappedNotificationChange: CaseIterable {
    case chatTapped
    case pushTapped
    case lockChanged
    case listRead

    var opensChat: Bool { self == .chatTapped || self == .listRead }
    var opensRoute: Bool { self != .chatTapped }
}

extension View {
    /// Tries to open what a tapped notification names whenever it, the list or the lock changes. `openChat`
    /// does not wait for the unlock: a tapped chat opens under the lock cover. What `openRoute` holds back
    /// while locked is the host's own check.
    @MainActor
    public func opensTappedNotifications(
        _ notifier: ReplyNotifier, listRead: Bool, locked: Bool,
        openChat: @escaping @MainActor () -> Void, openRoute: @escaping @MainActor () -> Void
    ) -> some View {
        let changed: @MainActor (TappedNotificationChange) -> Void = { change in
            if change.opensChat { openChat() }
            if change.opensRoute { openRoute() }
        }
        return onChange(of: notifier.pendingOpen) { _, _ in changed(.chatTapped) }
            .onChange(of: notifier.pendingRoute) { _, _ in changed(.pushTapped) }
            .onChange(of: locked) { _, _ in changed(.lockChanged) }
            .onChange(of: listRead) { _, _ in changed(.listRead) }
    }
}
#endif
