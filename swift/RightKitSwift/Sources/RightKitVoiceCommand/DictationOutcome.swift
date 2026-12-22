import Foundation

/// How one recording session ended.
public enum DictationStopOutcome<EngineTag: Equatable & Sendable>: Equatable, Sendable {
    case copied(text: String, sessionID: String, engine: EngineTag, action: IOSVoiceCommandAction?)
    case commandOnly(action: IOSVoiceCommandAction, sessionID: String)
    case failed(status: String, sessionID: String, audioURL: URL?)
    case empty(sessionID: String, audioURL: URL?)
    case cancelled(sessionID: String)

    /// True when the session ended without a failure or a cancel.
    public var succeeded: Bool {
        switch self {
        case .copied, .commandOnly, .empty: return true
        case .failed, .cancelled: return false
        }
    }

    public var terminal: DictationTerminalOutcome<EngineTag> {
        switch self {
        case let .copied(text, sessionID, engine, action):
            return .transcript(text: text, sessionID: sessionID, engine: engine, action: action)
        case let .commandOnly(action, sessionID):
            return .commandOnly(action, sessionID: sessionID)
        case let .failed(status, sessionID, audioURL):
            return .failed(DictationFailure(status: status, sessionID: sessionID, audioURL: audioURL))
        case let .empty(sessionID, audioURL):
            return .empty(sessionID: sessionID, audioURL: audioURL)
        case let .cancelled(sessionID):
            return .cancelled(sessionID: sessionID)
        }
    }
}

public enum DictationTerminalOutcome<EngineTag: Equatable & Sendable>: Equatable, Sendable {
    case transcript(text: String, sessionID: String, engine: EngineTag, action: IOSVoiceCommandAction?)
    case commandOnly(IOSVoiceCommandAction, sessionID: String)
    case empty(sessionID: String, audioURL: URL?)
    case cancelled(sessionID: String)
    case failed(DictationFailure)
}

public struct DictationFailure: Equatable, Sendable {
    public let status: String
    public let sessionID: String
    public let audioURL: URL?

    public init(status: String, sessionID: String, audioURL: URL?) {
        self.status = status
        self.sessionID = sessionID
        self.audioURL = audioURL
    }
}
