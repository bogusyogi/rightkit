import Foundation
import RightKitStore

/// What a host's transcript shortcuts read, under ``DictationResultRules``.
@MainActor
public struct TranscriptShortcutQueries {
    private let ledger: TranscriptLedger
    private let snapshot: @MainActor () -> DictationSnapshot?
    private let trace: @MainActor (String, [String: Any]) -> Void

    public init(
        ledger: TranscriptLedger,
        snapshot: @escaping @MainActor () -> DictationSnapshot?,
        trace: @escaping @MainActor (String, [String: Any]) -> Void
    ) {
        self.ledger = ledger
        self.snapshot = snapshot
        self.trace = trace
    }

    /// The latest transcript a shortcut may hand out, or nil.
    public func latest() -> String? {
        let current = snapshot()
        let latest = DictationResultRules.latestValue(
            latestTranscript: ledger.latestTranscript,
            snapshot: current
        )
        let transcript: String? = latest.isEmpty ? nil : latest
        trace("shortcut_latest_returned", [
            "chars": transcript?.count ?? 0,
            "has_value": transcript != nil,
            "current_terminal_empty": current?.errorCode == "empty",
        ])
        return transcript
    }

    /// The id a copy action quotes back, or "" when there is nothing to quote.
    public func copyResultID() -> String {
        let current = snapshot()
        return DictationResultRules.copyResultID(
            snapshot: current,
            latestResultID: ledger.latestTranscriptRecordID,
            latestSessionID: ledger.latestTranscriptDogfoodSessionID
        )?.uuidString ?? ""
    }

    /// The session whose copy `transcript` and `recordingID` confirm; a mismatch is recorded.
    public func confirmedCopySessionID(transcript: String, recordingID: String) -> String? {
        let current = snapshot()
        let sessionID = DictationResultRules.confirmedCopySessionID(
            transcript: transcript, recordingID: recordingID, snapshot: current,
            latestTranscript: ledger.latestTranscript,
            latestResultID: ledger.latestTranscriptRecordID,
            latestSessionID: ledger.latestTranscriptDogfoodSessionID
        )
        if sessionID == nil {
            trace("shortcut_clipboard_confirmation_rejected", [:])
        }
        return sessionID
    }
}
