#if os(macOS)
import RightKitHotkeys

/// A key for each window command while window management is on: the stored one, else the host's default.
/// An empty stored key leaves the command without one.
@MainActor
public final class RightKitWindowHotkeys {
    public typealias Failure = RightKitHotkeyBindingFailure<RightKitWindowAction>

    private let options: RightKitHotkeyText.Options
    private let defaultShortcut: (RightKitWindowAction) -> String
    private let shortcuts: RightKitHotkeyBindingSet<RightKitWindowAction>
    public private(set) var failures: [RightKitWindowAction: Failure] = [:]

    public init(options: RightKitHotkeyText.Options,
                defaultShortcut: @escaping (RightKitWindowAction) -> String) {
        self.options = options
        self.defaultShortcut = defaultShortcut
        shortcuts = RightKitHotkeyBindingSet(options: options)
    }

    func shortcut(for action: RightKitWindowAction, bindings: [String: String]) -> String {
        bindings[action.id] ?? defaultShortcut(action)
    }

    public func apply(enabled: Bool, bindings: [String: String]) {
        stop()
        guard enabled else { return }
        let wanted = RightKitWindowAction.allCases.map { (id: $0, text: shortcut(for: $0, bindings: bindings)) }
        failures = shortcuts.bind(wanted) { RightKitWindowActions.perform($0) }
    }

    public func stop() {
        shortcuts.unbindAll()
        failures = [:]
    }

    /// One row for each command, as a settings page in another process reads them.
    public func published(bindings: [String: String], title: (RightKitWindowAction) -> String,
                          groupTitle: (RightKitWindowActionGroup) -> String,
                          problem: (Failure) -> String) -> [[String: Any]] {
        RightKitWindowAction.allCases.map { action in
            var row: [String: Any] = RightKitHotkeyText.published(
                shortcut(for: action, bindings: bindings), options: options,
                problem: failures[action].map(problem) ?? "")
            row["id"] = action.id
            row["title"] = title(action)
            row["group"] = action.group.rawValue
            row["groupTitle"] = groupTitle(action.group)
            row["default"] = defaultShortcut(action)
            return row
        }
    }
}
#endif
