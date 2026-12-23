import Foundation

public enum RightKitTranscriptExportFormat: String, Codable, Sendable {
    case markdown
    case json

    public var fileExtension: String {
        switch self {
        case .markdown: return "md"
        case .json: return "json"
        }
    }

    public var contentType: String {
        switch self {
        case .markdown: return "text/markdown; charset=utf-8"
        case .json: return "application/json"
        }
    }
}

public protocol RightKitTranscriptExportInput {
    var transcriptExportSessionID: String { get }
    var transcriptExportTitle: String { get }
    var transcriptExportUserName: String? { get }
    var transcriptExportAssistantName: String? { get }
    var transcriptExportMessages: [RightKitTranscriptExportMessage] { get }
}

public extension RightKitTranscriptExportInput {
    var transcriptExportUserName: String? { nil }
    var transcriptExportAssistantName: String? { nil }
}

public struct RightKitTranscriptExportMessage: Codable, Equatable, Sendable {
    public enum Kind: String, Codable, Sendable {
        case text
        case options
        case activity
        case screen
        case unknown
    }

    public enum Role: String, Codable, Sendable {
        case bot
        case user
    }

    public var id: String
    public var role: Role
    public var kind: Kind
    public var at: Double
    public var text: String?
    public var card: RightKitTranscriptExportCard?
    public var tool: RightKitTranscriptExportTool?
    public var parentId: String?
    public var from: RightKitTranscriptExportSender?
    public var reactions: [RightKitTranscriptExportReaction]?
    public var comm: RightKitTranscriptExportCommChip?
    public var hasImage: Bool?

    public init(
        id: String,
        role: Role,
        kind: Kind,
        at: Double = 0,
        text: String? = nil,
        card: RightKitTranscriptExportCard? = nil,
        tool: RightKitTranscriptExportTool? = nil,
        parentId: String? = nil,
        from: RightKitTranscriptExportSender? = nil,
        reactions: [RightKitTranscriptExportReaction]? = nil,
        comm: RightKitTranscriptExportCommChip? = nil,
        hasImage: Bool? = nil
    ) {
        self.id = id
        self.role = role
        self.kind = kind
        self.at = at
        self.text = text
        self.card = card
        self.tool = tool
        self.parentId = parentId
        self.from = from
        self.reactions = reactions
        self.comm = comm
        self.hasImage = hasImage
    }
}

public struct RightKitTranscriptExportCard: Codable, Equatable, Sendable {
    public var title: String
    public var subtitle: String
    public var options: [String]
    public var answered: String?
    public var dismissed: Bool?
    public var requestId: String?
    public var tool: String?
    public var held: String?
    public var allowKey: String?

    public init(
        title: String,
        subtitle: String = "",
        options: [String] = [],
        answered: String? = nil,
        dismissed: Bool? = nil,
        requestId: String? = nil,
        tool: String? = nil,
        held: String? = nil,
        allowKey: String? = nil
    ) {
        self.title = title
        self.subtitle = subtitle
        self.options = options
        self.answered = answered
        self.dismissed = dismissed
        self.requestId = requestId
        self.tool = tool
        self.held = held
        self.allowKey = allowKey
    }
}

public struct RightKitTranscriptExportTool: Codable, Equatable, Sendable {
    public var name: String
    public var ok: Bool?
    public var spoken: String?
    public var setup: Bool?

    public init(name: String, ok: Bool? = nil, spoken: String? = nil, setup: Bool? = nil) {
        self.name = name
        self.ok = ok
        self.spoken = spoken
        self.setup = setup
    }
}

public struct RightKitTranscriptExportSender: Codable, Equatable, Sendable {
    public var botId: String
    public var name: String
    public var color: String

    public init(botId: String, name: String, color: String) {
        self.botId = botId
        self.name = name
        self.color = color
    }
}

public struct RightKitTranscriptExportReaction: Codable, Equatable, Sendable {
    public var emoji: String
    public var by: String

    public init(emoji: String, by: String) {
        self.emoji = emoji
        self.by = by
    }
}

public struct RightKitTranscriptExportCommChip: Codable, Equatable, Sendable {
    public var groupId: String
    public var withBotId: String
    public var withName: String
    public var withColor: String

    public init(groupId: String, withBotId: String, withName: String, withColor: String) {
        self.groupId = groupId
        self.withBotId = withBotId
        self.withName = withName
        self.withColor = withColor
    }
}

/// Words written into an exported file. The defaults are neutral.
public struct RightKitTranscriptExportWords: Sendable {
    public var userName: String
    public var assistantName: String
    public var title: String
    public var screenCapture: String
    public var answered: String

    public init(
        userName: String = "User",
        assistantName: String = "Bot",
        title: String = "conversation",
        screenCapture: String = "screen capture",
        answered: String = "answered"
    ) {
        self.userName = userName
        self.assistantName = assistantName
        self.title = title
        self.screenCapture = screenCapture
        self.answered = answered
    }
}

public struct RightKitTranscriptExportArtifact: Sendable {
    public var data: Data
    public var filename: String
    public var contentType: String

    public init(data: Data, filename: String, contentType: String) {
        self.data = data
        self.filename = filename
        self.contentType = contentType
    }
}

public enum RightKitTranscriptExportFormatter {
    public static func artifact(
        from input: any RightKitTranscriptExportInput,
        format: RightKitTranscriptExportFormat,
        words: RightKitTranscriptExportWords = .init()
    ) throws -> RightKitTranscriptExportArtifact {
        let title = normalizedTitle(input.transcriptExportTitle, words: words)
        let data: Data
        switch format {
        case .markdown:
            data = Data(markdown(from: input, title: title, words: words).utf8)
        case .json:
            let envelope = ExportEnvelope(
                name: title,
                threadId: input.transcriptExportSessionID,
                messages: input.transcriptExportMessages
            )
            let encoder = JSONEncoder()
            encoder.outputFormatting = [.prettyPrinted]
            data = try encoder.encode(envelope)
        }

        return RightKitTranscriptExportArtifact(
            data: data,
            filename: filename(title: title, format: format, fallback: words.title),
            contentType: format.contentType
        )
    }

    public static func markdown(
        from input: any RightKitTranscriptExportInput,
        words: RightKitTranscriptExportWords = .init()
    ) -> String {
        markdown(from: input, title: normalizedTitle(input.transcriptExportTitle, words: words), words: words)
    }

    public static func jsonData(
        from input: any RightKitTranscriptExportInput
    ) throws -> Data {
        try artifact(from: input, format: .json).data
    }

    public static func filename(
        title: String,
        format: RightKitTranscriptExportFormat,
        fallback: String = "conversation"
    ) -> String {
        let filtered = String.UnicodeScalarView(title.unicodeScalars.filter { scalar in
            (scalar.value >= 48 && scalar.value <= 57)
                || (scalar.value >= 65 && scalar.value <= 90)
                || (scalar.value >= 97 && scalar.value <= 122)
                || scalar == "_"
                || scalar == "-"
                || scalar == " "
        })
        let stem = String(filtered).trimmingCharacters(in: .whitespacesAndNewlines)
        let safeStem = String((stem.isEmpty ? fallback : stem).prefix(60))
        return "\(safeStem).\(format.fileExtension)"
    }

    private static func markdown(
        from input: any RightKitTranscriptExportInput,
        title: String,
        words: RightKitTranscriptExportWords
    ) -> String {
        let userName = nonEmpty(input.transcriptExportUserName) ?? words.userName
        let assistantName = nonEmpty(input.transcriptExportAssistantName)
        var lines = ["# \(title)", ""]

        for message in input.transcriptExportMessages {
            let who = message.role == .user
                ? userName
                : (nonEmpty(message.from?.name) ?? assistantName ?? words.assistantName)
            switch message.kind {
            case .text:
                guard let text = message.text, !text.isEmpty else { continue }
                lines += ["**\(who):**", "", text, ""]
            case .activity:
                guard let tool = message.tool else { continue }
                lines += ["> \(tool.name)", ""]
            case .screen:
                lines += ["> [\(words.screenCapture)]", ""]
            case .options:
                guard let card = message.card else { continue }
                let answer = nonEmpty(card.answered).map { " — \(words.answered): \($0)" } ?? ""
                lines += ["> \(card.title)\(answer)", ""]
            case .unknown:
                continue
            }
        }

        return lines.joined(separator: "\n")
    }

    private static func normalizedTitle(_ title: String, words: RightKitTranscriptExportWords) -> String {
        nonEmpty(title) ?? words.title
    }

    private static func nonEmpty(_ value: String?) -> String? {
        guard let value else { return nil }
        let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }

    private struct ExportEnvelope: Encodable {
        let name: String
        let threadId: String
        let messages: [RightKitTranscriptExportMessage]
    }
}
