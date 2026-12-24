import Foundation

/// What one process asks the recording's owner to do. Raw values are persisted.
public enum DictationCommandAction: String, Codable, Equatable, Sendable {
    case start
    case stop
    case stopAndCopy
    case cancel
}

/// Persisted cross-process dictation command. Property names are the stored JSON keys.
public struct DictationCommand: Codable, Equatable, Sendable, AppGroupCommand {
    public let requestID: UUID
    public let action: DictationCommandAction
    public let source: String
    public let issuedAt: Date
    public let expectedSessionID: String?

    public init(
        requestID: UUID = UUID(),
        action: DictationCommandAction,
        source: String,
        issuedAt: Date = Date(),
        expectedSessionID: String? = nil
    ) {
        self.requestID = requestID
        self.action = action
        self.source = source
        self.issuedAt = issuedAt
        self.expectedSessionID = expectedSessionID
    }
}

/// The dictation command queue in one App Group, with a trace of every submission.
public struct DictationCommandQueue: Sendable {
    public typealias Trace = @Sendable (_ event: String, _ fields: [String: Any]) -> Void

    private let queue: AppGroupCommandQueue<DictationCommand>
    private let trace: Trace

    public init(
        configuration: AppGroupConfiguration,
        queueKey: String,
        acknowledgedKey: String,
        limits: AppGroupCommandQueue<DictationCommand>.Limits = .init(),
        trace: @escaping Trace = { _, _ in }
    ) {
        queue = AppGroupCommandQueue(
            configuration: configuration,
            queueKey: queueKey,
            acknowledgedKey: acknowledgedKey,
            limits: limits
        )
        self.trace = trace
    }

    @discardableResult
    public func submit(
        _ action: DictationCommandAction,
        source: String,
        expectedSessionID: String? = nil,
        now: Date = Date()
    ) -> DictationCommand? {
        let command = DictationCommand(
            action: action,
            source: source,
            issuedAt: now,
            expectedSessionID: expectedSessionID
        )
        let fields: [String: Any] = [
            "action": action.rawValue,
            "source": source,
            "request_id": command.requestID.uuidString,
        ]
        guard let submitted = queue.submit(command, now: now) else {
            trace("dictation_command_submit_failed", fields)
            return nil
        }
        trace("dictation_command_submitted", fields)
        return submitted
    }

    public func pending(now: Date = Date()) -> [DictationCommand] {
        queue.pending(now: now)
    }

    public func claimAll(now: Date = Date()) -> [DictationCommand] {
        queue.claimAll(now: now)
    }

    public func acknowledge(_ requestIDs: [UUID]) {
        guard !requestIDs.isEmpty else { return }
        queue.acknowledge(requestIDs, now: Date())
    }

    public func lastAcknowledgedRequestID() -> UUID? {
        queue.lastAcknowledgedRequestID()
    }
}

/// What a shortcut, deep link or intent asks for.
public enum DictationShortcutKind: Equatable, Sendable {
    case toggle
    case start
    case stop
    case stopAndCopy
    case cancel
    case copyLatest
    case openApp

    /// The queued command this becomes. Nil for work only the app itself can do.
    public var commandAction: DictationCommandAction? {
        switch self {
        case .start: return .start
        case .stop, .stopAndCopy, .toggle: return .stopAndCopy
        case .cancel: return .cancel
        case .copyLatest, .openApp: return nil
        }
    }
}

/// A shortcut as a host saves and passes it. The raw values are stored names.
public enum DictationShortcutAction: String, Sendable {
    case toggleDictation
    case startDictation
    case stopDictation
    case stopAndCopyTranscript
    case cancelDictation
    case copyLatestTranscript
    case openApp

    public var dictationKind: DictationShortcutKind {
        switch self {
        case .toggleDictation: .toggle
        case .startDictation: .start
        case .stopDictation: .stop
        case .stopAndCopyTranscript: .stopAndCopy
        case .cancelDictation: .cancel
        case .copyLatestTranscript: .copyLatest
        case .openApp: .openApp
        }
    }
}

public enum DictationCommandSubmission: Equatable, Sendable {
    /// Saved as the app's pending action; there is no command to wait on.
    case handedToApp
    case queued(DictationCommand)
    case rejected(DictationCommandAction)

    /// Sends `kind` to the process that owns the recording and wakes it. Nothing is
    /// signalled when the queue refuses the command.
    public static func submit(
        _ kind: DictationShortcutKind,
        source: String,
        queue: () -> DictationCommandQueue,
        expectedSessionID: () -> String?,
        savePendingAction: () -> Void,
        wake: () -> Void
    ) -> DictationCommandSubmission {
        guard let action = kind.commandAction else {
            savePendingAction()
            wake()
            return .handedToApp
        }
        let sessionID = expectedSessionID()
        guard let command = queue().submit(action, source: source, expectedSessionID: sessionID) else {
            return .rejected(action)
        }
        wake()
        return .queued(command)
    }
}
