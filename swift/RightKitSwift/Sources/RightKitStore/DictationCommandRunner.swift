import Foundation

/// The recording owner that carries out queued dictation commands.
@MainActor
public protocol DictationCommandHost: AnyObject {
    var commandSessionID: String? { get }
    var isRecording: Bool { get }
    /// True while there is a start, recording or finalization that a cancel could stop.
    var hasCancellableWork: Bool { get }
    func claimCommands() -> [DictationCommand]
    func acknowledgeCommands(_ requestIDs: [UUID])
    func writeSnapshot(_ mutate: (inout DictationSnapshot) -> Void)
    func startDictation(source: String) async throws
    func stopDictation(source: String) async throws
    func cancelDictation(source: String) async throws
    func traceCommand(_ event: String, fields: [String: Any])
}

/// Claims the queued commands and runs each against the host, acknowledging every one exactly once
/// and publishing why a command could not run.
public enum DictationCommandRunner {
    @MainActor
    public static func drain(_ host: DictationCommandHost) async {
        let commands = host.claimCommands()
        guard !commands.isEmpty else { return }
        for command in commands {
            if let expected = command.expectedSessionID,
               command.action != .start,
               expected != host.commandSessionID {
                host.traceCommand("dictation_command_skipped_session_mismatch", fields: [
                    "action": command.action.rawValue,
                    "request_id": command.requestID.uuidString,
                    "expected_session_id": expected,
                ])
                if host.isRecording {
                    host.writeSnapshot { snap in
                        snap.acknowledgedRequestID = command.requestID
                        snap.errorCode = "session_mismatch"
                    }
                } else {
                    publishFailure(host, requestID: command.requestID, sessionID: expected, errorCode: "session_mismatch")
                }
                host.acknowledgeCommands([command.requestID])
                continue
            }
            host.writeSnapshot { snap in
                snap.acknowledgedRequestID = command.requestID
            }
            host.traceCommand("dictation_command_acknowledged", fields: [
                "action": command.action.rawValue,
                "source": command.source,
                "request_id": command.requestID.uuidString,
            ])
            switch command.action {
            case .start:
                guard !host.isRecording else {
                    publishFailure(host, requestID: command.requestID, sessionID: host.commandSessionID, errorCode: "already_recording")
                    host.acknowledgeCommands([command.requestID])
                    continue
                }
                do {
                    try await host.startDictation(source: command.source)
                } catch {
                    host.traceCommand("dictation_command_start_failed", fields: [
                        "source": command.source,
                        "error": String(describing: error),
                    ])
                }
            case .stop, .stopAndCopy:
                guard host.isRecording else {
                    publishFailure(host, requestID: command.requestID, sessionID: command.expectedSessionID, errorCode: "not_recording")
                    host.acknowledgeCommands([command.requestID])
                    continue
                }
                try? await host.stopDictation(source: command.source)
            case .cancel:
                guard host.hasCancellableWork else {
                    host.writeSnapshot { snap in
                        snap.acknowledgedRequestID = command.requestID
                        snap.phase = .cancelled
                        snap.errorCode = nil
                    }
                    host.acknowledgeCommands([command.requestID])
                    continue
                }
                try? await host.cancelDictation(source: command.source)
            }
            host.acknowledgeCommands([command.requestID])
        }
    }

    @MainActor
    public static func publishFailure(
        _ host: DictationCommandHost, requestID: UUID, sessionID: String?, errorCode: String
    ) {
        host.writeSnapshot { snap in
            snap.phase = .failed
            snap.sessionID = sessionID
            snap.startedAt = nil
            snap.micLevel = nil
            snap.resultID = nil
            snap.acknowledgedRequestID = requestID
            snap.errorCode = errorCode
        }
    }
}
