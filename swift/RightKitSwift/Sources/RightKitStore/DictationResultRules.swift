import Foundation

/// Which saved transcript a shortcut may hand out, and which copy it may confirm.
public enum DictationResultRules {
    /// Empty while a dictation is in progress, or after one that ended with no words.
    public static func latestValue(latestTranscript: String, snapshot: DictationSnapshot?) -> String {
        if snapshot?.isActiveWork == true { return "" }
        guard let snapshot,
              snapshot.sessionID != nil,
              snapshot.phase == .failed,
              snapshot.errorCode == "empty" else {
            return latestTranscript
        }
        return ""
    }

    /// The result id a copy action may quote: only the ready dictation that saved the latest record.
    public static func copyResultID(
        snapshot: DictationSnapshot?, latestResultID: UUID?, latestSessionID: String
    ) -> UUID? {
        guard let snapshot, snapshot.phase == .ready,
              let id = snapshot.resultID,
              id == latestResultID,
              snapshot.sessionID == latestSessionID else { return nil }
        return id
    }

    public static func confirmedCopySessionID(
        transcript: String, recordingID: String, snapshot: DictationSnapshot?,
        latestTranscript: String, latestResultID: UUID?, latestSessionID: String
    ) -> String? {
        guard let snapshot, snapshot.phase == .ready,
              let id = UUID(uuidString: recordingID), id == snapshot.resultID,
              id == latestResultID, let sessionID = snapshot.sessionID,
              sessionID == latestSessionID,
              !transcript.isEmpty, transcript == latestTranscript else { return nil }
        return sessionID
    }
}
