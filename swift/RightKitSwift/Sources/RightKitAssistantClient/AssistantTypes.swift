import Foundation
import RightKitPresentation

/// The assistant features a paired computer offers, read from the protocol methods it advertises.
public struct AssistantAbilities: Sendable, Equatable {
    public var ask: Bool
    public var inbox: Bool
    public var push: Bool
    public var approvals: Bool
    public var act: Bool
    public var profile: Bool
    public var thread: Bool

    public init(
        ask: Bool = false, inbox: Bool = false, push: Bool = false, approvals: Bool = false,
        act: Bool = false, profile: Bool = false, thread: Bool = false
    ) {
        self.ask = ask
        self.inbox = inbox
        self.push = push
        self.approvals = approvals
        self.act = act
        self.profile = profile
        self.thread = thread
    }

    /// Reads the abilities from the method names a computer lists in its hello reply.
    public init(advertisedMethods methods: [String]) {
        self.init(
            ask: methods.contains("ask.start") && methods.contains("ask.result"),
            inbox: methods.contains("inbox.list"),
            push: methods.contains("push.register"),
            approvals: methods.contains("held.list") && methods.contains("schedule.pending")
                && methods.contains("rule.pending"),
            act: methods.contains("act.start") && methods.contains("act.result"),
            profile: methods.contains("profile.questions") && methods.contains("profile.answer"),
            thread: methods.contains("thread.read")
        )
    }
}

/// One line of the conversation thread a computer keeps.
public struct AssistantThreadLine: Decodable, Sendable, Equatable, Identifiable {
    public struct Author: Decodable, Sendable, Equatable {
        public let kind: String

        public init(kind: String) { self.kind = kind }
    }

    public let id: String
    public let author: Author
    public let body: String
    public let createdMillis: Double

    public init(id: String, author: Author, body: String, createdMillis: Double) {
        self.id = id
        self.author = author
        self.body = body
        self.createdMillis = createdMillis
    }

    public var fromPerson: Bool { author.kind == "person" }
    public var created: Date { Date(timeIntervalSince1970: createdMillis / 1000) }

    private enum CodingKeys: String, CodingKey {
        case id = "message_id"
        case author
        case body
        case createdMillis = "created_at_ms"
    }
}

/// A page of the conversation thread and the order number of its last line.
public struct AssistantThreadAnswer: Decodable, Sendable, Equatable {
    public let lastOrder: Int
    public let messages: [AssistantThreadLine]

    public init(lastOrder: Int, messages: [AssistantThreadLine]) {
        self.lastOrder = lastOrder
        self.messages = messages
    }

    private enum CodingKeys: String, CodingKey {
        case lastOrder = "last_order"
        case messages
    }
}

/// A question the computer asks the owner to fill in a profile area.
public struct ProfileThreadQuestion: Sendable, Equatable, Identifiable {
    public let area: String
    public let key: String
    public let prompt: String?
    public let reason: String
    public let current: String?

    public init(area: String, key: String, prompt: String?, reason: String, current: String?) {
        self.area = area
        self.key = key
        self.prompt = prompt
        self.reason = reason
        self.current = current
    }

    public var id: String { "\(area)/\(key)" }

    /// Whether it asks again about an entry past its review date.
    public var isReview: Bool { reason == "stale" }
}

/// Which Inbox items to list: the live ones, or all of them.
public enum AgentInboxState: String, Sendable {
    case active, all
}

/// One finding in the owner's Inbox, with the actions the owner may take on it.
public struct AgentInboxItem: Identifiable, Sendable, Hashable {
    public struct Action: Identifiable, Sendable, Hashable {
        public let id: String
        public let label: String
        public let done: Bool

        public init(id: String, label: String, done: Bool) {
            self.id = id
            self.label = label
            self.done = done
        }
    }

    public let id: String
    public let finding: String
    public let rule: String
    public let state: String
    public let urgent: Bool
    public let created: Date
    public let snoozeUntil: Date?
    public let evidenceCount: Int
    public let actions: [Action]

    public init(
        id: String, finding: String, rule: String, state: String, urgent: Bool, created: Date,
        snoozeUntil: Date?, evidenceCount: Int, actions: [Action]
    ) {
        self.id = id
        self.finding = finding
        self.rule = rule
        self.state = state
        self.urgent = urgent
        self.created = created
        self.snoozeUntil = snoozeUntil
        self.evidenceCount = evidenceCount
        self.actions = actions
    }

    public var standing: InboxStanding { InboxStanding(state) }
    public var isLive: Bool { standing.live }
}

/// The settled answer of a question sent to a computer.
public struct AskResult: Sendable, Equatable {
    public let status: String
    public let finished: Bool
    public let text: String?
    public let error: String?
    public var errorCode: String?

    public init(status: String, finished: Bool, text: String?, error: String?, errorCode: String? = nil) {
        self.status = status
        self.finished = finished
        self.text = text
        self.error = error
        self.errorCode = errorCode
    }
}

/// Wording helpers for the profile questions.
public enum AssistantProfileText {
    /// Turns a profile area slug such as "work-history" into a capitalised label such as "Work history".
    public static func areaName(_ slug: String) -> String {
        let words = slug.replacingOccurrences(of: "-", with: " ").replacingOccurrences(of: "_", with: " ")
        return words.prefix(1).uppercased() + words.dropFirst()
    }
}
