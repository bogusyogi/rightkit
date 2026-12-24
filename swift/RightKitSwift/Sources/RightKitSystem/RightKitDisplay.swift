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

    public static func identifier(of screen: NSScreen) -> String? {
        let screenNumber = NSDeviceDescriptionKey("NSScreenNumber")
        guard let number = screen.deviceDescription[screenNumber] as? NSNumber,
              let unmanaged = CGDisplayCreateUUIDFromDisplayID(number.uint32Value)
        else { return nil }
        let uuid = unmanaged.takeRetainedValue()
        return CFUUIDCreateString(nil, uuid) as String
    }

    /// Every screen that has an identifier, in the system's order.
    @MainActor
    public static var connected: [RightKitDisplay] {
        NSScreen.screens.compactMap { screen in
            identifier(of: screen).map { RightKitDisplay(id: $0, name: screen.localizedName) }
        }
    }
}
#endif
