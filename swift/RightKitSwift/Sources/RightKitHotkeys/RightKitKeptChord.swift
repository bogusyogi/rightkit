#if os(macOS)
import AppKit

/// A priority chord with the status line the host shows for it. Each change of state is reported once.
@MainActor
public final class RightKitKeptChord {
    public enum State: Equatable {
        case started
        case failed(RightKitPriorityChord.Failure)
    }

    private let chord: RightKitPriorityChord
    private var wanted: RightKitHotkeyCombo?
    private var noted: (combo: RightKitHotkeyCombo, state: State)?

    public private(set) var status: String?
    /// The words for a failure of `combo`. Nil leaves no status.
    public var statusLine: ((RightKitHotkeyCombo, RightKitPriorityChord.Failure) -> String)?
    public var onState: ((RightKitHotkeyCombo, State) -> Void)?
    public var onPress: (() -> Void)?
    /// A retry started the tap.
    public var onStarted: (() -> Void)?
    public var onChange: (() -> Void)?

    public init(chord: RightKitPriorityChord) {
        self.chord = chord
        chord.onPress = { [weak self] in self?.onPress?() }
        chord.onRetry = { [weak self] _ in self?.retry() }
    }

    public func start(_ combo: RightKitHotkeyCombo) -> Bool {
        wanted = combo
        switch chord.start(combo) {
        case .alreadyRunning:
            return true
        case .started:
            status = nil
            note(combo, .started)
            return true
        case .failed(let failure):
            status = statusLine?(combo, failure)
            note(combo, .failed(failure))
            return false
        }
    }

    public func stop() {
        chord.stop()
        wanted = nil
        noted = nil
        status = nil
    }

    private func note(_ combo: RightKitHotkeyCombo, _ state: State) {
        if let noted, noted.combo == combo, noted.state == state { return }
        noted = (combo, state)
        onState?(combo, state)
    }

    private func retry() {
        guard let wanted else { return }
        let before = status
        if start(wanted) {
            onStarted?()
            onChange?()
        } else if status != before {
            onChange?()
        }
    }
}

@MainActor
public enum RightKitHotkeyAlert {
    /// Shows an informational alert and returns the index of the chosen button.
    public static func choose(title: String, text: String, buttons: [String]) -> Int {
        let alert = NSAlert()
        alert.alertStyle = .informational
        alert.messageText = title
        alert.informativeText = text
        for button in buttons { alert.addButton(withTitle: button) }
        NSApp.activate()
        return alert.runModal().rawValue - NSApplication.ModalResponse.alertFirstButtonReturn.rawValue
    }

    /// Asks once ever for `flag`, which is a user default the host names. `shown` runs when the
    /// question is about to be asked.
    public static func askOnce(flag: String, title: String, text: String, accept: String, decline: String,
                               shown: () -> Void, onAccept: @escaping @MainActor () -> Void) {
        guard !UserDefaults.standard.bool(forKey: flag) else { return }
        UserDefaults.standard.set(true, forKey: flag)
        shown()
        DispatchQueue.main.async {
            MainActor.assumeIsolated {
                if choose(title: title, text: text, buttons: [accept, decline]) == 0 { onAccept() }
            }
        }
    }
}
#endif
