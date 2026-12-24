#if os(macOS)
import AppKit

/// A connected screen under an identifier that lasts across restarts and reconnections.
public struct RightKitDisplay: Identifiable, Equatable, Sendable {
    public let id: String
    public let name: String

    public init(id: String, name: String) {
        self.id = id
        self.name = name
    }

    /// Every screen that has an identifier, in the system's order.
    @MainActor
    public static var connected: [RightKitDisplay] {
        NSScreen.screens.compactMap { screen in
            screen.rightKitDisplayUUID.map { RightKitDisplay(id: $0, name: screen.localizedName) }
        }
    }
}
#endif
