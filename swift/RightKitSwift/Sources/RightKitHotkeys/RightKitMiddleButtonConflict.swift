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

    /// What the person chose, as hosts save it.
    public enum Choice: String, CaseIterable, Sendable {
        case ask, override, standDown

        /// Any other saved text takes the button.
        public init(saved: String) { self = Choice(rawValue: saved) ?? .override }

        public var policy: Policy {
            switch self {
            case .ask: .ask
            case .standDown: .standDown
            case .override: .takeButton
            }
        }

        /// Whether a feature on the middle button listens at all.
        public func listens(enabled: Bool) -> Bool { enabled && self != .standDown }

        /// Puts the question only while the feature is on and the person has not answered; nil means it was
        /// not put.
        public func asking(enabled: Bool, keepsButton: () -> Bool) -> Choice? {
            guard enabled, self == .ask else { return nil }
            return Self.answered(keepsButton: keepsButton())
        }

        /// The answer to "which program keeps the middle button".
        public static func answered(keepsButton: Bool) -> Choice { keepsButton ? .override : .standDown }
    }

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
