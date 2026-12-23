#if os(macOS)
import AppKit

/// Stands between a middle-button gesture and another running utility that may also claim the button.
@MainActor
public final class RightKitMiddleButtonConflict {
    public enum Policy: Sendable {
        case takeButton
        case standDown
        case ask
    }

    private static let known: [(prefix: String, title: String)] = [
        ("bettertouchtool", "BetterTouchTool"),
        ("mac mouse fix", "Mac Mouse Fix"),
        ("steermouse", "SteerMouse"),
        ("logi options", "Logitech Options"),
        ("logitech options", "Logitech Options"),
        ("logioptionsplus", "Logitech Options+"),
        ("logitech g hub", "Logitech G HUB"),
        ("lghub", "Logitech G HUB"),
        ("usb overdrive", "USB Overdrive"),
        ("karabiner", "Karabiner-Elements"),
    ]

    private var asked = false

    public init() {}

    public static func holder() -> String? {
        holder(among: NSWorkspace.shared.runningApplications.map { $0.localizedName ?? "" })
    }

    static func holder(among names: [String]) -> String? {
        for name in names {
            let lower = name.lowercased()
            if let hit = known.first(where: { lower.hasPrefix($0.prefix) }) { return hit.title }
        }
        return nil
    }

    /// Whether this press belongs to the host. The first press beside a known utility is refused and
    /// `ask` is called once, on a later turn of the main queue, with the utility's name.
    public func allow(_ policy: Policy, ask: @escaping @MainActor (String) -> Void) -> Bool {
        switch policy {
        case .standDown: return false
        case .ask:
            guard let name = Self.holder() else { return true }
            if !asked {
                asked = true
                DispatchQueue.main.async { MainActor.assumeIsolated { ask(name) } }
                return false
            }
            return true
        case .takeButton: return true
        }
    }
}
#endif
