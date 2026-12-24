#if os(macOS)
import Foundation

/// The host side of ``RightKitMainHotkeyLifecycle``: what goes with the main key as its settings change.
@MainActor
public protocol RightKitMainHotkeyLifecycleHost: RightKitMainHotkeyHost, Sendable {
    /// Releases every key but the main one.
    func releaseOtherKeys()
    /// Binds those keys and returns a line for each that is not live.
    func bindOtherKeys() -> [String]
    /// The user picked another key, so the stored answer is cleared. Called on a later turn of the main queue.
    func forgetConflictAnswer()
    /// The feature is on; called before its keys are bound.
    func mainKeyTurnedOn()
    /// The feature is off and its keys are released.
    func mainKeyTurnedOff()
}

/// Binds and releases a feature's keys as its settings change.
@MainActor
public final class RightKitMainHotkeyLifecycle<Key: Equatable> {
    private var state = RightKitMainHotkeyState<Key>()
    private var mainProblem: String?
    private let answers: RightKitHotkeyConflictAnswers
    /// Why a key is not live, nil when every key is.
    public private(set) var problem: String?

    public init(answers: RightKitHotkeyConflictAnswers) {
        self.answers = answers
    }

    /// Changes the key on the app's own account, so the stored answer stays.
    public func moveKey(to key: Key, store: (Key) -> Void) {
        state.willMoveKey()
        store(key)
    }

    public func apply<Host: RightKitMainHotkeyLifecycleHost>(enabled: Bool, key: Key, conflict: String, host: Host)
    where Host.Key == Key {
        host.releaseOtherKeys()
        let change = state.apply(enabled: enabled, key: key, conflict: conflict)
        if change.dropAnswer {
            DispatchQueue.main.async { [weak host] in MainActor.assumeIsolated { host?.forgetConflictAnswer() } }
        }
        guard enabled else {
            host.releaseMainKey()
            host.stopKeyTap()
            mainProblem = nil
            problem = nil
            host.mainKeyTurnedOff()
            return
        }
        host.mainKeyTurnedOn()
        if change.changed {
            mainProblem = RightKitMainHotkey.bind(key, conflict: answers.choice(conflict), host: host)
        }
        let problems = [mainProblem].compactMap { $0 } + host.bindOtherKeys()
        problem = problems.isEmpty ? nil : problems.joined(separator: " ")
    }
}

extension RightKitHotkeyConflictAnswers {
    /// Whether the question about `key` still stands: the feature is on, the key is unchanged and no answer
    /// is stored.
    public func isStillOpen<Key: Equatable>(_ key: Key, current: Key, enabled: Bool, stored: String) -> Bool {
        enabled && current == key && stored.isEmpty
    }

    /// Carries an answer out: moves the key when another was offered, keeps the answer, and opens the
    /// host's chooser when the user wants another key.
    @MainActor
    public func apply<Key: Equatable>(
        _ answer: RightKitHotkeyConflictQuestion<Key>.Answer,
        move: (Key) -> Void, store: (String) -> Void, chooseAnother: () -> Void
    ) {
        if case .yield(let offer?) = answer { move(offer) }
        store(word(after: answer))
        if case .chooseAnother = answer { chooseAnother() }
    }
}
#endif
