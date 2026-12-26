#if !os(watchOS)
import Foundation
import Observation

/// One question, approval or plan a session is waiting on.
public struct SessionPendingItem: Identifiable, Equatable, Sendable {
    public let sessionID: String
    public let sessionTitle: String
    public var interaction: ApprovalInteractionState

    public var id: String { "\(sessionID)/\(interaction.id)" }

    public static func waiting(in events: [ProtocolEvent], session: SessionSummary) -> [SessionPendingItem] {
        var waiting: [ApprovalInteractionState] = []
        for event in events {
            var closed: String?
            switch event.kind {
            case "toolApprovalRequested", "userQuestionAsked", "planPresented":
                guard let asked = event.displayMessage()?.interaction else { break }
                waiting.removeAll { $0.id == asked.id }
                waiting.append(asked)
            case "toolApprovalResolved": closed = event.toolCallId
            case "userQuestionAnswered": closed = event.questionId
            case "planResolved", "planApproved", "planRejected": closed = event.planId
            case "sessionTurnFinished", "runInterrupted": waiting.removeAll()
            default: break
            }
            if let closed { waiting.removeAll { $0.id == closed } }
        }
        return waiting.map {
            SessionPendingItem(sessionID: session.id, sessionTitle: session.title, interaction: $0)
        }
    }
}

/// Pending cards across sessions. A session whose history could not be read keeps what it already showed,
/// and the order on screen is kept, so a refresh never swaps the card under a half-typed answer.
@MainActor
@Observable
public final class SessionPendingDock {
    public private(set) var items: [SessionPendingItem] = []
    public var selectedID: String?
    @ObservationIgnored private var answered: Set<String> = []
    @ObservationIgnored private let failureMessage: String

    public init(failureMessage: String) {
        self.failureMessage = failureMessage
    }

    public var current: SessionPendingItem? {
        items.first { $0.id == selectedID } ?? items.first
    }

    public func clear() {
        items = []
        selectedID = nil
    }

    public func refresh(sessions: [SessionSummary], using client: any DaemonClienting) async {
        let asking = sessions.filter { $0.chatState?.needsYou != false }
        let fetched = await withTaskGroup(
            of: (String, [SessionPendingItem]?).self,
            returning: [String: [SessionPendingItem]].self
        ) { group in
            for session in asking {
                group.addTask {
                    guard let events = try? await client.eventHistory(session: session.id) else {
                        return (session.id, nil)
                    }
                    return (session.id, SessionPendingItem.waiting(in: events, session: session))
                }
            }
            var result: [String: [SessionPendingItem]] = [:]
            for await (id, found) in group {
                result[id] = found
            }
            return result
        }

        let found = asking.flatMap { session in
            fetched[session.id] ?? items.filter { $0.sessionID == session.id }
        }.filter { !answered.contains($0.id) }

        var next = items.compactMap { shown -> SessionPendingItem? in
            guard var latest = found.first(where: { $0.id == shown.id }) else { return nil }
            latest.interaction.status = shown.interaction.status
            return latest
        }
        next += found.filter { item in !next.contains { $0.id == item.id } }
        if next != items { items = next }
    }

    public func submit(
        _ action: ApprovalInteractionAction, for item: SessionPendingItem, using client: any DaemonClienting
    ) async {
        guard let index = items.firstIndex(where: { $0.id == item.id }),
              items[index].interaction.submit(action) else { return }
        selectedID = item.id
        let session = item.sessionID
        let request = item.interaction.id
        do {
            switch (item.interaction.kind, action) {
            case (.toolApproval, .approve), (.toolApproval, .decline):
                try await client.resolveToolApproval(
                    session: session, toolCallId: request, approved: action == .approve,
                    execpolicyAmendment: nil
                )
            case (.plan, .approve), (.plan, .decline):
                try await client.resolvePlan(session: session, planId: request, approved: action == .approve)
            case (.question, .answer(let answer)):
                try await client.answerQuestion(
                    session: session, questionId: request,
                    answers: [answer.trimmingCharacters(in: .whitespacesAndNewlines)]
                )
            default:
                return
            }
            answered.insert(item.id)
            items.removeAll { $0.id == item.id }
        } catch {
            if let latest = items.firstIndex(where: { $0.id == item.id }) {
                items[latest].interaction.fail(failureMessage)
            }
        }
    }
}
#endif
