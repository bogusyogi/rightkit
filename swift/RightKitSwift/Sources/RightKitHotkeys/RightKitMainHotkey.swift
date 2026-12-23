#if os(macOS)
import Carbon.HIToolbox

/// What the user decided about a main key another app also answers.
public enum RightKitHotkeyConflictChoice: Sendable {
    /// Keep the key ahead of the other app with an event tap.
    case takeOver
    /// Leave the key to whoever else holds it.
    case yield
    /// Not decided yet.
    case ask
}

/// The app side of ``RightKitMainHotkey``: registration, the event tap, the question and its words.
@MainActor
public protocol RightKitMainHotkeyHost: AnyObject {
    associatedtype Key: Equatable

    func releaseMainKey()
    func startKeyTap(_ key: Key) -> Bool
    func stopKeyTap()
    /// Registers the key and returns why it could not.
    func registerKey(_ key: Key) -> String?
    func holders(of key: Key) -> [RightKitHotkeyHolder]
    func askWhoKeeps(_ key: Key, holders: [RightKitHotkeyHolder], refused: Bool)
    func yieldedLine(_ key: Key, holders: [RightKitHotkeyHolder]) -> String
    func registeredAfterTapFailed(_ key: Key)
}

@MainActor
public enum RightKitMainHotkey {
    /// Binds `key` the way the choice asks and returns the line to show when it is not live.
    public static func bind<Host: RightKitMainHotkeyHost>(_ key: Host.Key, conflict: RightKitHotkeyConflictChoice,
                                                          host: Host) -> String? {
        switch conflict {
        case .takeOver:
            host.releaseMainKey()
            if host.startKeyTap(key) { return nil }
            let problem = host.registerKey(key)
            if problem == nil { host.registeredAfterTapFailed(key) }
            return problem
        case .yield:
            host.stopKeyTap()
            let holders = host.holders(of: key)
            if !holders.isEmpty {
                host.releaseMainKey()
                return host.yieldedLine(key, holders: holders)
            }
            return host.registerKey(key)
        case .ask:
            host.stopKeyTap()
            let problem = host.registerKey(key)
            let holders = host.holders(of: key)
            let refused = problem != nil
            if refused || !holders.isEmpty {
                host.askWhoKeeps(key, holders: holders, refused: refused)
            }
            return problem
        }
    }
}

/// Which parts of the main key's settings changed since they were last applied.
public struct RightKitMainHotkeyState<Key: Equatable> {
    private var key: Key?
    private var movedByApp = false
    private var applied: (enabled: Bool, key: Key, conflict: String)?

    public init() {}

    /// The app is about to change the key itself, so the stored answer stays.
    public mutating func willMoveKey() { movedByApp = true }

    /// `dropAnswer`: the user picked another key, so the stored answer no longer applies.
    /// `changed`: the key has to be bound again.
    public mutating func apply(enabled: Bool, key: Key, conflict: String) -> (dropAnswer: Bool, changed: Bool) {
        let moved = movedByApp
        movedByApp = false
        let dropAnswer = self.key != nil && self.key != key && !moved && !conflict.isEmpty
        self.key = key
        let changed = applied.map { $0.enabled != enabled || $0.key != key || $0.conflict != conflict } ?? true
        applied = (enabled, key, conflict)
        return (dropAnswer, changed)
    }
}

/// One typed shortcut to bind.
public struct RightKitTypedHotkey {
    public let text: String
    /// What the shortcut opens, named when the key is taken.
    public let name: String
    /// False when there is nothing to open, which reads as an unreadable shortcut.
    public let isUsable: Bool
    public let perform: @MainActor () -> Void

    public init(text: String, name: String, isUsable: Bool = true, perform: @escaping @MainActor () -> Void) {
        self.text = text
        self.name = name
        self.isUsable = isUsable
        self.perform = perform
    }
}

extension RightKitKeyedHotkeys {
    /// Binds each entry at `firstID` plus its position and returns a line for each that is not live.
    /// A nil entry holds its position and binds nothing.
    public func bind(_ entries: [RightKitTypedHotkey?], from firstID: UInt32,
                     parse: (String) -> RightKitHotkeyCombo?,
                     unreadable: (_ text: String) -> String,
                     taken: (_ text: String, _ name: String) -> String) -> [String] {
        var problems: [String] = []
        for (position, entry) in entries.enumerated() {
            guard let entry else { continue }
            guard entry.isUsable, let combo = parse(entry.text) else {
                problems.append(unreadable(entry.text))
                continue
            }
            let result = bind(id: firstID + UInt32(position), keyCode: combo.keyCode,
                              modifiers: combo.modifiers, entry.perform)
            if result != noErr {
                problems.append(taken(entry.text, entry.name))
            }
        }
        return problems
    }
}
#endif
