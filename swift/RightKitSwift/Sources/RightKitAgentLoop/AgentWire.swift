import Foundation

/// The words this module puts in the errors it throws. The app supplies them, so the module holds no product
/// wording. In the two budget templates, `{cap}` is replaced by the dollar amount.
public struct AgentWording: Sendable {
    public var endpointNotWebAddress: String
    public var endpointNotHTTPS: String
    public var couldNotReach: String
    public var connectionEnded: String
    public var noHTTPAnswer: String
    public var requestNotBuilt: String
    public var noContentInAnswer: String
    public var noChoicesInAnswer: String
    public var capsInvalid: String
    public var capsMissing: String
    public var overDailyCap: String
    public var overMonthlyCap: String
    public var recordNotSaved: String
    public var recordUnreadable: String

    public init(
        endpointNotWebAddress: String,
        endpointNotHTTPS: String,
        couldNotReach: String,
        connectionEnded: String,
        noHTTPAnswer: String,
        requestNotBuilt: String,
        noContentInAnswer: String,
        noChoicesInAnswer: String,
        capsInvalid: String,
        capsMissing: String,
        overDailyCap: String,
        overMonthlyCap: String,
        recordNotSaved: String,
        recordUnreadable: String
    ) {
        self.endpointNotWebAddress = endpointNotWebAddress
        self.endpointNotHTTPS = endpointNotHTTPS
        self.couldNotReach = couldNotReach
        self.connectionEnded = connectionEnded
        self.noHTTPAnswer = noHTTPAnswer
        self.requestNotBuilt = requestNotBuilt
        self.noContentInAnswer = noContentInAnswer
        self.noChoicesInAnswer = noChoicesInAnswer
        self.capsInvalid = capsInvalid
        self.capsMissing = capsMissing
        self.overDailyCap = overDailyCap
        self.overMonthlyCap = overMonthlyCap
        self.recordNotSaved = recordNotSaved
        self.recordUnreadable = recordUnreadable
    }
}

public struct AgentToolSpec: Sendable {
    public let name: String
    public let description: String
    public let schemaJSON: String

    public init(name: String, description: String, schemaJSON: String) {
        self.name = name
        self.description = description
        self.schemaJSON = schemaJSON
    }
}

public struct AgentToolCall: Sendable, Hashable {
    public let id: String
    public let name: String
    public let argumentsJSON: String

    public init(id: String, name: String, argumentsJSON: String) {
        self.id = id
        self.name = name
        self.argumentsJSON = argumentsJSON
    }
}

public enum AgentTurn: Sendable {
    case user(String)
    case assistant(text: String, calls: [AgentToolCall])
    case toolResult(callID: String, name: String, text: String)
}

public struct AgentReply: Sendable {
    public var text: String
    public var calls: [AgentToolCall]
    public var inputTokens: Int?
    public var outputTokens: Int?

    public init(text: String, calls: [AgentToolCall], inputTokens: Int?, outputTokens: Int?) {
        self.text = text
        self.calls = calls
        self.inputTokens = inputTokens
        self.outputTokens = outputTokens
    }
}

public protocol AgentProvider: Sendable {
    func complete(
        system: String,
        turns: [AgentTurn],
        tools: [AgentToolSpec],
        model: String,
        maxOutputTokens: Int
    ) async throws -> AgentReply
}

public enum AgentBilling: Sendable {
    case notBilled
    case unknown
}

/// The failures of an agent call. The text in each case is the text the owner sees, as the app worded it.
public enum AgentError: Error, Sendable {
    case notReady(String)
    case budget(String)
    case http(status: Int, message: String)
    case unknownOutcome(String)
    case notSent(String)
    case malformed(String)
    case tooManySteps

    public var billing: AgentBilling {
        switch self {
        case .http(let status, _): [400, 401, 403, 404, 413, 422, 429].contains(status) ? .notBilled : .unknown
        case .notSent, .notReady, .budget: .notBilled
        case .unknownOutcome, .malformed, .tooManySteps: .unknown
        }
    }
}
