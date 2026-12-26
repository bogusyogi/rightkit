// One conversation as a Live Activity source. The host maps its transcript to a status and supplies
// the bot and the wording.
public enum SessionActivityStatus: Equatable, Sendable {
    case waiting(requestId: String, title: String, detail: String, options: [String], refusal: String?, isPermission: Bool)
    case working(line: String)
    case idle
}

/// What a waiting conversation is asking for.
public enum SessionActivityRequest: Sendable {
    case toolApproval
    case plan
    case question
}

public struct SessionActivityLabels: Sendable {
    public let approve: String
    public let deny: String
    public let reject: String
    public let working: String

    public init(approve: String, deny: String, reject: String, working: String) {
        self.approve = approve
        self.deny = deny
        self.reject = reject
        self.working = working
    }
}

extension SessionActivityStatus {
    /// The waiting status with the choices its request takes; only a tool approval is a permission.
    public static func pending(
        requestID: String, title: String, detail: String,
        request: SessionActivityRequest, labels: SessionActivityLabels
    ) -> Self {
        let refusal: String?
        switch request {
        case .toolApproval: refusal = labels.deny
        case .plan: refusal = labels.reject
        case .question: refusal = nil
        }
        return .waiting(
            requestId: requestID, title: title, detail: detail,
            options: refusal.map { [$0, labels.approve] } ?? [], refusal: refusal,
            isPermission: request == .toolApproval)
    }

    public static func busy(_ lastText: String?, labels: SessionActivityLabels) -> Self {
        .working(line: lastText ?? labels.working)
    }
}

#if canImport(ActivityKit) && os(iOS)
import Combine
import Foundation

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
        case let .waiting(requestId, title, detail, options, refusal, isPermission):
            subject.send(.init(updates: [.init(
                bot: bot,
                kind: .needsYou,
                line: detail.isEmpty ? title : detail,
                card: .init(
                    isPending: true,
                    requestId: requestId,
                    options: options,
                    refusal: refusal,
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

    /// Clears this source's activity.
    public func end() {
        subject.send(.init())
    }
}

/// The Live Activity source of whichever conversation is open; switching ends the previous one first.
@MainActor
public final class SessionActivitySlot {
    public private(set) var adapter: SessionActivityAdapter?
    private var coordinator: AnyObject?

    public init() {}

    /// `attach` returns the coordinator observing the new adapter, which the slot keeps alive.
    public func rebind(
        to sessionID: String?,
        responder: @escaping @MainActor (String, String) async -> Void,
        attach: (SessionActivityAdapter) -> AnyObject
    ) {
        adapter?.end()
        guard let sessionID else {
            adapter = nil
            coordinator = nil
            return
        }
        let next = SessionActivityAdapter(sessionID: sessionID, responder: responder)
        coordinator = attach(next)
        adapter = next
    }
}
#endif
