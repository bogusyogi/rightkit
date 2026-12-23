import Foundation

/// The reply to the hello call: the protocol methods a computer serves.
public struct AssistantHello: Decodable, Sendable {
    public let methods: [String]

    public init(methods: [String]) { self.methods = methods }
}

/// The reply to a profile answer: how the computer filed it.
public struct AssistantProfileSaved: Decodable, Sendable {
    public let outcome: String?

    public init(outcome: String?) { self.outcome = outcome }
}

/// The reply to a profile questions call.
public struct AssistantProfileQuestions: Decodable, Sendable {
    public struct Row: Decodable, Sendable {
        public let area: String
        public let key: String
        public let prompt: String?
        public let reason: String
        public let current: String?
    }

    public let questions: [Row]

    public init(questions: [Row]) { self.questions = questions }

    public var threadQuestions: [ProfileThreadQuestion] {
        questions.map {
            ProfileThreadQuestion(area: $0.area, key: $0.key, prompt: $0.prompt, reason: $0.reason, current: $0.current)
        }
    }
}

/// The reply to starting a question.
public struct AssistantAskStarted: Decodable, Sendable {
    public let taskId: String

    public init(taskId: String) { self.taskId = taskId }
}

/// The reply to a question's result call.
public struct AssistantAskAnswer: Decodable, Sendable {
    public let status: String
    public let finished: Bool
    public let text: String?
    public let error: String?
    public let errorCode: String?

    private enum Keys: String, CodingKey { case status, finished, text, error }
    private struct Body: Decodable {
        let message: String
        let code: String
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: Keys.self)
        status = try c.decode(String.self, forKey: .status)
        finished = try c.decode(Bool.self, forKey: .finished)
        text = try c.decodeIfPresent(String.self, forKey: .text)
        let body = try c.decodeIfPresent(Body.self, forKey: .error)
        error = body?.message
        errorCode = body?.code
    }

    public var result: AskResult {
        AskResult(status: status, finished: finished, text: text, error: error, errorCode: errorCode)
    }
}

/// The reply to an Inbox list call.
public struct AssistantInboxList: Decodable, Sendable {
    public struct Row: Decodable, Sendable {
        public struct ActionRow: Decodable, Sendable {
            public let id: String
            public let label: String
            public let done: Bool

            private enum Keys: String, CodingKey { case id, label, done }

            public init(from decoder: Decoder) throws {
                let c = try decoder.container(keyedBy: Keys.self)
                id = try c.decode(String.self, forKey: .id)
                label = (try? c.decode(String.self, forKey: .label)) ?? id
                done = (try? c.decode(Bool.self, forKey: .done)) ?? false
            }
        }

        public let id: String
        public let finding: String
        public let rule: String
        public let state: String
        public let urgent: Bool
        public let createdAt: Int64
        public let snoozeUntil: Int64?
        public let evidenceCount: Int
        public let actions: [ActionRow]

        private enum Keys: String, CodingKey {
            case id, finding, rule, state, urgent, createdAt, snoozeUntil, evidenceCount, actions
        }

        public init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: Keys.self)
            id = try c.decode(String.self, forKey: .id)
            finding = try c.decode(String.self, forKey: .finding)
            state = try c.decode(String.self, forKey: .state)
            rule = (try? c.decode(String.self, forKey: .rule)) ?? ""
            urgent = (try? c.decode(Bool.self, forKey: .urgent)) ?? false
            createdAt = (try? c.decode(Int64.self, forKey: .createdAt)) ?? 0
            snoozeUntil = try? c.decode(Int64.self, forKey: .snoozeUntil)
            evidenceCount = (try? c.decode(Int.self, forKey: .evidenceCount)) ?? 0
            actions = (try? c.decode([ActionRow].self, forKey: .actions)) ?? []
        }
    }

    public let items: [Row]

    public init(items: [Row]) { self.items = items }

    public var agentItems: [AgentInboxItem] {
        items.map { row in
            AgentInboxItem(
                id: row.id, finding: row.finding, rule: row.rule, state: row.state, urgent: row.urgent,
                created: Date(timeIntervalSince1970: Double(row.createdAt)),
                snoozeUntil: row.snoozeUntil.map { Date(timeIntervalSince1970: Double($0)) },
                evidenceCount: row.evidenceCount,
                actions: row.actions.map { AgentInboxItem.Action(id: $0.id, label: $0.label, done: $0.done) }
            )
        }
    }
}
