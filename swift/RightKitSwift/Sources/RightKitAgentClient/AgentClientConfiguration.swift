#if !os(watchOS)
import Foundation
import RightKitApprovals

public struct AgentClientText: Sendable {
    public var linkNotInBuild = "The device link library is not part of this build."
    public var installSkillUnsupported = "This device does not install skills on a remote runtime."
    public var linkInstallSkillUnsupported = "This device does not install skills on a computer."
    public var deadStream = "Event stream reconnecting..."
    public var notLive = "Session is not running. Send a message to resume it."
    public var toolSkipped = "Tool was skipped"
    public var answerRequired = "Answer required"
    public var unableToSubmit = "Unable to submit response"
    public var kindTitle: @Sendable (ApprovalInteractionKind) -> String = { $0.rawValue }
    public var refusal: @Sendable (_ code: String, _ message: String) -> String = { code, message in
        message.isEmpty ? code : message
    }
    public var protocolMismatch: @Sendable (
        _ supported: String, _ engine: String, _ appVersion: String, _ engineVersion: String
    ) -> String = { supported, engine, appVersion, engineVersion in
        "Protocol mismatch: \(supported) and \(engine) (app \(appVersion), engine \(engineVersion))"
    }
    public var contractMismatch: @Sendable (
        _ supported: String, _ engine: String, _ appVersion: String, _ engineVersion: String
    ) -> String = { supported, engine, appVersion, engineVersion in
        "Contract mismatch: \(supported) and \(engine) (app \(appVersion), engine \(engineVersion))"
    }

    public init() {}
}

public struct AgentClientConfiguration: Sendable {
    public var transport: any LinkTransport = UnavailableLinkTransport()
    public var deviceLinkEnabled = false
    public var wireRevision2 = false
    public var approvals: ApprovalProofBuilder?
    public var untrustedContextTag = "untrusted-context"
    public var text = AgentClientText()

    public init() {}
}

public enum AgentClient {
    nonisolated(unsafe) public static var configuration = AgentClientConfiguration()
}
#endif
