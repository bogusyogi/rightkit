import Foundation

public enum DictationResultWaitError: Error, Equatable, Sendable {
    case timedOut(requestID: UUID)
    case failed(code: String)
    case cancelled
    case staleResult
}

public struct DictationResultRecord: Equatable, Sendable {
    public let id: UUID
    public let sessionID: String
    public let text: String

    public init(id: UUID, sessionID: String, text: String) {
        self.id = id
        self.sessionID = sessionID
        self.text = text
    }
}

/// What a recording owner's failure code says.
public enum DictationFailureReason: Equatable, Sendable {
    case notRecording
    /// The recording the command named has already ended.
    case sessionEnded
    case other

    public init(code: String) {
        switch code {
        case "not_recording": self = .notRecording
        case "session_mismatch": self = .sessionEnded
        default: self = .other
        }
    }
}

/// Why a stop asked of another process produced no transcript.
public enum DictationStopRequestError: Error, Equatable, Sendable {
    case rejected
    case timedOut
    case notRecording
    case failed(code: String)
    case cancelled
    case staleResult

    public init(_ error: DictationResultWaitError) {
        switch error {
        case .timedOut: self = .timedOut
        case let .failed(code):
            self = DictationFailureReason(code: code) == .other ? .failed(code: code) : .notRecording
        case .cancelled: self = .cancelled
        case .staleResult: self = .staleResult
        }
    }
}

/// Waits for the recording's owner to publish the result of one command.
public enum DictationResultWaiter {
    public typealias SnapshotReader = () -> DictationSnapshot?
    public typealias TranscriptReader = (UUID) -> DictationResultRecord?
    public typealias Clock = () -> UInt64

    public static let defaultTimeoutNanoseconds: UInt64 = 20_000_000_000
    public static let pollNanoseconds: UInt64 = 50_000_000

    /// Reads a result only while it is still the ledger's latest one for the session.
    public static func readStableTranscript(
        resultID: UUID,
        expectedSessionID: String?,
        ledger: TranscriptLedger,
        attempts: Int = 3
    ) -> DictationResultRecord? {
        guard let expectedSessionID else { return nil }
        for _ in 0..<attempts {
            guard let record = ledger.displayTranscriptRecord(id: resultID),
                  record.dogfoodSessionID == expectedSessionID else {
                return nil
            }
            guard ledger.latestTranscriptRecordID == resultID,
                  ledger.latestTranscriptDogfoodSessionID == expectedSessionID else {
                continue
            }
            return DictationResultRecord(id: resultID, sessionID: expectedSessionID, text: record.text)
        }
        return nil
    }

    public static func wait(
        for command: DictationCommand,
        after baseline: DictationSnapshot?,
        timeoutNanoseconds: UInt64 = defaultTimeoutNanoseconds,
        pollNanoseconds: UInt64 = DictationResultWaiter.pollNanoseconds,
        readSnapshot: @escaping SnapshotReader,
        readTranscript: @escaping TranscriptReader,
        now: @escaping Clock = { DispatchTime.now().uptimeNanoseconds }
    ) async throws -> String {
        let baselineRevision = baseline?.revision ?? 0
        let baselineResultID = baseline?.resultID
        let deadline = now() &+ timeoutNanoseconds

        while true {
            try Task.checkCancellation()
            if let snapshot = readSnapshot(),
               snapshot.revision > baselineRevision,
               snapshot.acknowledgedRequestID == command.requestID,
               snapshot.sessionID == command.expectedSessionID {
                switch snapshot.phase {
                case .ready:
                    guard let resultID = snapshot.resultID else {
                        return ""
                    }
                    guard resultID != baselineResultID,
                          let result = readTranscript(resultID),
                          result.id == resultID,
                          result.sessionID == command.expectedSessionID else {
                        throw DictationResultWaitError.staleResult
                    }
                    return result.text
                case .failed:
                    if snapshot.errorCode == "empty" {
                        return ""
                    }
                    throw DictationResultWaitError.failed(code: snapshot.errorCode ?? "failed")
                case .cancelled:
                    throw DictationResultWaitError.cancelled
                case .idle, .starting, .recording, .stopping, .transcribing:
                    break
                }
            }

            guard now() < deadline else {
                throw DictationResultWaitError.timedOut(requestID: command.requestID)
            }
            try await Task.sleep(nanoseconds: pollNanoseconds)
        }
    }
}
