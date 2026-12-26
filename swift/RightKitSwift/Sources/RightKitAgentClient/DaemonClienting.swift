#if !os(watchOS)
import Foundation

public struct MessageDeliveryReceipt: Codable, Equatable, Sendable {
    public enum State: String, Codable, Equatable, Sendable {
        case delivered, queued, sent, held, refused, unsupported, unknown

        public var isNotDelivered: Bool {
            self == .refused || self == .unsupported
        }
    }

    public let state: State
    public let msgId: String?

    public init(state: State, msgId: String? = nil) {
        self.state = state
        self.msgId = msgId
    }

    enum CodingKeys: String, CodingKey {
        case state, msgId
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        let raw = (try? c.decode(String.self, forKey: .state)) ?? ""
        state = State(rawValue: raw) ?? .unknown
        msgId = try? c.decodeIfPresent(String.self, forKey: .msgId)
    }
}

public protocol DaemonClienting: Sendable {
    func health() async -> Bool

    func listSessions() async throws -> [SessionSummary]

    func orchestrationSettings() async throws -> OrchestrationSettings

    func eventHistory(session id: String) async throws -> [ProtocolEvent]

    func events(session id: String, after seq: Int) -> AsyncThrowingStream<ProtocolEvent, Error>

    func sendMessage(
        session id: String, text: String, nonce: String, workspaceRoot: String?
    ) async throws -> MessageDeliveryReceipt?

    func resolveToolApproval(
        session id: String, toolCallId: String, approved: Bool, execpolicyAmendment: [String]?
    ) async throws

    func installSkill(
        slug: String, content: String, name: String?, description: String?, tags: [String]
    ) async throws

    func answerQuestion(session id: String, questionId: String, answers: [String]) async throws

    func resolvePlan(session id: String, planId: String, approved: Bool) async throws

    func interrupt(session id: String) async throws

    func steer(session id: String, text: String) async throws

    func setModel(session id: String, model: String) async throws

    func createSession(title: String, workspaceRoot: String) async throws -> String

    func deleteSession(id: String) async throws
}

public enum DaemonClientFactory {
    nonisolated(unsafe) public static var make: (@Sendable (DaemonConfig) -> any DaemonClienting)?

    public static func client(for config: DaemonConfig) -> (any DaemonClienting)? {
        make?(config)
    }
}
#endif
