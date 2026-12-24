#if DEBUG
import Foundation
import RightKitStore

/// State a test launch writes before the app reads it. Never in a release build.
public enum DebugSeeding {
    /// Writes false to `key` for `resetFlag`, then true for `completeFlag`.
    public static func completionFlag(
        _ key: String, resetFlag: String, completeFlag: String, defaults: UserDefaults = .standard
    ) {
        if DebugLaunch.isSet(resetFlag) { defaults.set(false, forKey: key) }
        if DebugLaunch.isSet(completeFlag) { defaults.set(true, forKey: key) }
    }

    /// Replaces the history with `newestFirst`, saving the oldest first.
    public static func replaceHistory(of ledger: TranscriptLedger, with newestFirst: [String]) {
        ledger.clearTranscripts()
        for text in newestFirst.reversed() {
            ledger.saveLatestTranscript(text, polishedText: text)
        }
    }

    /// Queues the action named after `flag`; without one, discards any action left queued.
    public static func queueAction<Action: RawRepresentable>(
        flag: String,
        arguments: LaunchArguments = LaunchArguments(),
        queue: (Action) -> Void,
        discard: () -> Void
    ) where Action.RawValue == String {
        guard let action = arguments.value(for: flag).flatMap(Action.init(rawValue:)) else {
            discard()
            return
        }
        queue(action)
    }
}
#endif
