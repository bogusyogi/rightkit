// What a Live Activity shows for one agent, and the question it can ask. No ActivityKit dependency, so a
// host's widget extension and unit tests read the same rules.
import Foundation

public enum AgentActivityUpdateKind: String, Equatable, Sendable {
    case needsYou
    case working
    case toReview
}

public struct AgentActivityBot: Equatable, Sendable {
    public let id: String
    public let threadId: String
    public let name: String
    public let color: String
    public let face: String

    public init(
        id: String,
        threadId: String,
        name: String,
        color: String,
        face: String = "idle"
    ) {
        self.id = id
        self.threadId = threadId
        self.name = name
        self.color = color
        self.face = face
    }
}

public struct AgentActivityCard: Equatable, Sendable {
    public let isPending: Bool
    public let requestId: String?
    public let options: [String]
    /// The one of `options` that refuses the request.
    public let refusal: String?
    public let isPermission: Bool
    public let title: String

    public init(
        isPending: Bool = false,
        requestId: String? = nil,
        options: [String] = [],
        refusal: String? = nil,
        isPermission: Bool = false,
        title: String = ""
    ) {
        self.isPending = isPending
        self.requestId = requestId
        self.options = options
        self.refusal = refusal
        self.isPermission = isPermission
        self.title = title
    }
}

public struct AgentActivityUpdate: Equatable, Sendable {
    public let bot: AgentActivityBot
    public let kind: AgentActivityUpdateKind
    public let line: String
    public let card: AgentActivityCard?

    public init(
        bot: AgentActivityBot,
        kind: AgentActivityUpdateKind,
        line: String,
        card: AgentActivityCard? = nil
    ) {
        self.bot = bot
        self.kind = kind
        self.line = line
        self.card = card
    }

    /// The host words each case with the agent's name; only a waiting agent reads as needing the person.
    public func headline(needsYou: (_ name: String) -> String, working: (_ name: String) -> String) -> String {
        kind == .needsYou ? needsYou(bot.name) : working(bot.name)
    }

    public var displayLine: String { line.isEmpty ? (card?.title ?? "") : line }
    public var pendingRequestId: String? { card?.isPending == true ? card?.requestId : nil }
    public var pendingOptions: [String] { card?.isPending == true ? (card?.options ?? []) : [] }
    public var pendingRefusal: String? { card?.isPending == true ? card?.refusal : nil }
    public var isPermission: Bool { card?.isPermission ?? false }
}

public struct AgentActivityState: Equatable, Sendable {
    public let updates: [AgentActivityUpdate]

    public init(updates: [AgentActivityUpdate] = []) {
        self.updates = updates
    }
}

/// The content of a Live Activity that can ask the person something. The stored Codable shape stays the host's.
public protocol AgentActivityContent {
    /// The raw value of an `AgentActivityUpdateKind`.
    var kind: String { get }
    var requestId: String? { get }
    var options: [String] { get }
    var refusal: String? { get }
}

/// A request that can be answered on the activity, with the choices it takes.
public struct AgentActivityQuestion: Equatable, Sendable {
    public struct Option: Equatable, Identifiable, Sendable {
        public let label: String
        public let refuses: Bool
        public var id: String { label }
    }

    public let requestId: String
    public let options: [Option]
}

extension AgentActivityContent {
    /// Nil for a kind this build does not know.
    public var updateKind: AgentActivityUpdateKind? { AgentActivityUpdateKind(rawValue: kind) }

    /// Nil unless the activity waits for the person on a request that has choices.
    public var question: AgentActivityQuestion? {
        guard kind == AgentActivityUpdateKind.needsYou.rawValue, let requestId, !options.isEmpty else { return nil }
        return AgentActivityQuestion(
            requestId: requestId, options: options.map { .init(label: $0, refuses: $0 == refusal) })
    }
}

extension AgentActivityBot {
    public static func face(busy: Bool) -> String { busy ? "focused" : "idle" }
}
