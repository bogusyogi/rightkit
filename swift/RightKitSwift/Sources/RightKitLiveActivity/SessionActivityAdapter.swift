// One conversation as a Live Activity source. The host maps its transcript to a status and supplies
// the bot and the wording.
#if canImport(ActivityKit) && os(iOS)
import Combine
import Foundation

public enum SessionActivityStatus: Equatable, Sendable {
    case waiting(requestId: String, title: String, detail: String, options: [String], isPermission: Bool)
    case working(line: String)
    case idle
}

@MainActor
public final class SessionActivityAdapter: AgentActivityEventAdapter {
    public let sessionID: String
    private let responder: @MainActor (String, String) async -> Void
    private let subject = CurrentValueSubject<AgentActivityState, Never>(.init())

    public init(
        sessionID: String,
        responder: @escaping @MainActor (String, String) async -> Void
    ) {
        self.sessionID = sessionID
        self.responder = responder
    }

    public var liveActivityState: AnyPublisher<AgentActivityState, Never> {
        subject.eraseToAnyPublisher()
    }

    public func publish(_ status: SessionActivityStatus, bot: AgentActivityBot) {
        switch status {
        case let .waiting(requestId, title, detail, options, isPermission):
            subject.send(.init(updates: [.init(
                bot: bot,
                kind: .needsYou,
                line: detail.isEmpty ? title : detail,
                card: .init(
                    isPending: true,
                    requestId: requestId,
                    options: options,
                    isPermission: isPermission,
                    title: title
                )
            )]))
        case let .working(line):
            subject.send(.init(updates: [.init(
                bot: bot,
                kind: .working,
                line: line
            )]))
        case .idle:
            subject.send(.init())
        }
    }

    public func answer(
        threadId: String,
        requestId: String,
        choice: String,
        isPermission: Bool
    ) async {
        guard threadId == sessionID else { return }
        await responder(requestId, choice)
    }
}
#endif
