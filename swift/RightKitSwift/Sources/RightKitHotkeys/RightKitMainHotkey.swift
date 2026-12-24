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

/// The words a host stores for a ``RightKitHotkeyConflictChoice``. Any other text is not decided yet.
public struct RightKitHotkeyConflictAnswers: Sendable {
    public let takeOver: String
    public let yield: String

    public init(takeOver: String, yield: String) {
        self.takeOver = takeOver
        self.yield = yield
    }

    public var stored: [String] { [takeOver, yield] }

    /// What an answer keeps: every answer but taking the key over leaves it to the other app.
    public func word<Key: Equatable>(after answer: RightKitHotkeyConflictQuestion<Key>.Answer) -> String {
        if case .takeOver = answer { return takeOver }
        return self.yield
    }

    public func choice(_ stored: String) -> RightKitHotkeyConflictChoice {
        switch stored {
        case takeOver: return .takeOver
        case yield: return .yield
        default: return .ask
        }
    }
}

/// Asks who keeps a main key that another app also answers, one question at a time.
@MainActor
public final class RightKitHotkeyConflictQuestion<Key: Equatable> {
    public enum Answer {
        case takeOver
        /// Leave the key to the other app. The host moves to `offer`, the free key the question named.
        case yield(offer: Key?)
        case chooseAnother
    }

    private let alternatives: [Key]
    private let holders: (Key) -> [RightKitHotkeyHolder]
    private var asking = false

    /// `alternatives` are the keys to offer instead, best first; one that has a holder is passed over.
    public init(alternatives: [Key], holders: @escaping (Key) -> [RightKitHotkeyHolder]) {
        self.alternatives = alternatives
        self.holders = holders
    }

    public func alternative(to key: Key) -> Key? {
        alternatives.first { $0 != key && holders($0).isEmpty }
    }

    /// Asks on a later turn of the main queue if the question is `stillOpen` then. False when one is
    /// already waiting. `words` gets the holders' names and the free key; its buttons are, in order,
    /// take over, leave it, choose another.
    public func ask(_ key: Key, holders: [RightKitHotkeyHolder], stillOpen: @escaping @MainActor () -> Bool,
                    words: @escaping @MainActor (_ names: [String], _ offer: Key?)
                        -> (title: String, text: String, buttons: [String]),
                    answered: @escaping @MainActor (Answer) -> Void) -> Bool {
        guard !asking else { return false }
        asking = true
        let names = holders.map(\.name)
        DispatchQueue.main.async { [weak self] in
            MainActor.assumeIsolated {
                guard let self else { return }
                defer { self.asking = false }
                guard stillOpen() else { return }
                let offer = self.alternative(to: key)
                let text = words(names, offer)
                switch RightKitHotkeyAlert.choose(title: text.title, text: text.text, buttons: text.buttons) {
                case 0: answered(.takeOver)
                case 1: answered(.yield(offer: offer))
                default: answered(.chooseAnother)
                }
            }
        }
        return true
    }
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
