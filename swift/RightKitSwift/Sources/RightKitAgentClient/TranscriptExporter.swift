#if !os(watchOS)
import Foundation

public enum TranscriptExportFormat: String, Codable, Sendable, CaseIterable {
    case markdown
    case json
    case plainText

    public var title: String {
        switch self {
        case .markdown: return "Markdown"
        case .json: return "JSON"
        case .plainText: return "Plain text"
        }
    }

    public var fileExtension: String {
        switch self {
        case .markdown: return "md"
        case .json: return "json"
        case .plainText: return "txt"
        }
    }

    public var contentType: String {
        switch self {
        case .markdown: return "text/markdown"
        case .json: return "application/json"
        case .plainText: return "text/plain"
        }
    }
}

public struct TranscriptExportDocument: Codable, Equatable, Sendable {
    public static let currentSchema = "transcript-export.v1"

    public let schemaVersion: String
    public let sessionId: String?
    public let title: String?
    public let messages: [TranscriptMessage]

    public init(
        messages: [TranscriptMessage],
        sessionId: String? = nil,
        title: String? = nil,
        schemaVersion: String = TranscriptExportDocument.currentSchema
    ) {
        self.schemaVersion = schemaVersion
        self.sessionId = sessionId
        self.title = title
        self.messages = messages
    }
}

/// The host's names inside exported files.
public struct TranscriptExportIdentity: Sendable {
    public var heading: String
    public var assistantName: String
    public var schema: String
    public var filenamePrefix: String

    public init(
        heading: String = "Transcript",
        assistantName: String = "Assistant",
        schema: String = TranscriptExportDocument.currentSchema,
        filenamePrefix: String = "transcript"
    ) {
        self.heading = heading
        self.assistantName = assistantName
        self.schema = schema
        self.filenamePrefix = filenamePrefix
    }
}

public struct TranscriptExporter {
    public let identity: TranscriptExportIdentity
    public let directory: URL
    private let fileManager: FileManager

    public init(
        identity: TranscriptExportIdentity = TranscriptExportIdentity(),
        directory: URL = FileManager.default.temporaryDirectory,
        fileManager: FileManager = .default
    ) {
        self.identity = identity
        self.directory = directory
        self.fileManager = fileManager
    }

    public func markdown(
        for messages: [TranscriptMessage],
        sessionId: String? = nil,
        title: String? = nil
    ) -> String {
        var lines = ["# \(identity.heading)", ""]
        if let title = Self.nonEmpty(title) {
            lines += ["- Session: \(title)", ""]
        }
        if let sessionId = Self.nonEmpty(sessionId) {
            lines += ["- Session ID: \(sessionId)", ""]
        }

        if messages.isEmpty {
            lines += ["_No visible conversation messages yet._", ""]
        } else {
            for message in messages {
                lines += ["## \(roleHeading(message.role))", ""]
                let text = message.text.trimmingCharacters(in: .whitespacesAndNewlines)
                if message.role == .tool || message.role == .error {
                    lines += Self.fenced(text.isEmpty ? "_Empty message_" : text, language: "text")
                } else if text.isEmpty {
                    lines.append("_Empty message_")
                } else {
                    lines.append(text)
                }
                if let diff = message.diff, !diff.isEmpty {
                    lines.append("")
                    lines += Self.fenced(diff.trimmingCharacters(in: .whitespacesAndNewlines), language: "diff")
                }
                lines.append("")
            }
        }

        return lines.joined(separator: "\n").trimmingCharacters(in: .newlines) + "\n"
    }

    public func jsonDocument(
        for messages: [TranscriptMessage],
        sessionId: String? = nil,
        title: String? = nil
    ) -> TranscriptExportDocument {
        TranscriptExportDocument(
            messages: messages, sessionId: sessionId, title: title, schemaVersion: identity.schema
        )
    }

    public func jsonData(
        for messages: [TranscriptMessage],
        sessionId: String? = nil,
        title: String? = nil
    ) throws -> Data {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
        return try encoder.encode(jsonDocument(for: messages, sessionId: sessionId, title: title))
    }

    public func write(
        messages: [TranscriptMessage],
        format: TranscriptExportFormat,
        sessionId: String? = nil,
        title: String? = nil
    ) throws -> URL {
        try fileManager.createDirectory(at: directory, withIntermediateDirectories: true)
        let filename = self.filename(sessionId: sessionId, title: title, format: format)
        let url = directory.appendingPathComponent(filename, isDirectory: false)
        let data: Data
        switch format {
        case .markdown:
            data = Data(markdown(for: messages, sessionId: sessionId, title: title).utf8)
        case .plainText:
            let body = messages.map { "\($0.role.rawValue.capitalized)\n\($0.text)" }.joined(separator: "\n\n")
            data = Data(([title, body].compactMap { $0 }).joined(separator: "\n\n").utf8)
        case .json:
            data = try jsonData(for: messages, sessionId: sessionId, title: title)
        }
        try Self.writeAtomically(data, to: url, fileManager: fileManager)
        return url
    }

    public static func writeAtomically(
        _ data: Data,
        to url: URL,
        fileManager: FileManager = .default
    ) throws {
        let directory = url.deletingLastPathComponent()
        try fileManager.createDirectory(at: directory, withIntermediateDirectories: true)
        let temporary = directory.appendingPathComponent(
            ".\(url.lastPathComponent).\(UUID().uuidString).tmp",
            isDirectory: false
        )
        do {
            try data.write(to: temporary, options: .atomic)
            if fileManager.fileExists(atPath: url.path) {
                _ = try fileManager.replaceItemAt(url, withItemAt: temporary)
            } else {
                try fileManager.moveItem(at: temporary, to: url)
            }
        } catch {
            try? fileManager.removeItem(at: temporary)
            throw error
        }
    }

    public func filename(
        sessionId: String? = nil,
        title: String? = nil,
        format: TranscriptExportFormat
    ) -> String {
        let titlePart = Self.safeFilenamePart(title ?? "session")
        let idPart = Self.safeFilenamePart(sessionId ?? "").prefix(8)
        let stem = idPart.isEmpty ? "\(identity.filenamePrefix)-\(titlePart)" : "\(identity.filenamePrefix)-\(titlePart)-\(idPart)"
        return "\(stem).\(format.fileExtension)"
    }

    public static func safeFilenamePart(_ value: String) -> String {
        let scalars = value.trimmingCharacters(in: .whitespacesAndNewlines).unicodeScalars
        var output = ""
        var lastWasSeparator = false
        for scalar in scalars {
            let allowed = (scalar.value >= 48 && scalar.value <= 57)
                || (scalar.value >= 65 && scalar.value <= 90)
                || (scalar.value >= 97 && scalar.value <= 122)
                || scalar == "." || scalar == "_" || scalar == "-"
            if allowed {
                output.unicodeScalars.append(scalar)
                lastWasSeparator = false
            } else if !lastWasSeparator {
                output.append("-")
                lastWasSeparator = true
            }
        }
        output = output.trimmingCharacters(in: CharacterSet(charactersIn: "-._"))
        return String(output.prefix(64)).isEmpty ? "session" : String(output.prefix(64))
    }

    public static func sanitizeFilename(_ value: String) -> String {
        safeFilenamePart(value)
    }

    private static func nonEmpty(_ value: String?) -> String? {
        guard let value else { return nil }
        let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }

    private func roleHeading(_ role: MessageRole) -> String {
        switch role {
        case .user: return "User"
        case .assistant: return identity.assistantName
        case .tool: return "Tool"
        case .approval: return "Approval"
        case .error: return "Error"
        }
    }

    private static func fenced(_ text: String, language: String) -> [String] {
        let longestRun = text.split(separator: "\n", omittingEmptySubsequences: false)
            .map { line -> Int in
                var run = 0
                var longest = 0
                for character in line {
                    if character == "`" {
                        run += 1
                        longest = max(longest, run)
                    } else {
                        run = 0
                    }
                }
                return longest
            }
            .max() ?? 0
        let fence = String(repeating: "`", count: max(3, longestRun + 1))
        return ["\(fence)\(language)", text, fence]
    }
}

extension MessageRole: Codable {
    public init(from decoder: Decoder) throws {
        let raw = try decoder.singleValueContainer().decode(String.self)
        guard let role = MessageRole(rawValue: raw) else {
            throw DecodingError.dataCorruptedError(
                in: try decoder.singleValueContainer(),
                debugDescription: "Unknown transcript role: \(raw)"
            )
        }
        self = role
    }

    public func encode(to encoder: Encoder) throws {
        var container = encoder.singleValueContainer()
        try container.encode(rawValue)
    }
}

extension TranscriptMessage: Codable {
    private enum CodingKeys: String, CodingKey {
        case id, role, text, toolCallId, streaming, nonce, diff, toolActivity, interaction
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self.init(
            id: try container.decode(String.self, forKey: .id),
            role: try container.decode(MessageRole.self, forKey: .role),
            text: try container.decode(String.self, forKey: .text),
            toolCallId: try container.decodeIfPresent(String.self, forKey: .toolCallId),
            streaming: try container.decodeIfPresent(Bool.self, forKey: .streaming) ?? false,
            nonce: try container.decodeIfPresent(String.self, forKey: .nonce),
            diff: try container.decodeIfPresent(String.self, forKey: .diff),
            toolActivity: try container.decodeIfPresent(ToolActivity.self, forKey: .toolActivity),
            interaction: try container.decodeIfPresent(ApprovalInteractionState.self, forKey: .interaction)
        )
    }

    public func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(id, forKey: .id)
        try container.encode(role, forKey: .role)
        try container.encode(text, forKey: .text)
        try container.encodeIfPresent(toolCallId, forKey: .toolCallId)
        try container.encode(streaming, forKey: .streaming)
        try container.encodeIfPresent(nonce, forKey: .nonce)
        try container.encodeIfPresent(diff, forKey: .diff)
        try container.encodeIfPresent(toolActivity, forKey: .toolActivity)
        try container.encodeIfPresent(interaction, forKey: .interaction)
    }
}
#endif
