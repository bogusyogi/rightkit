#if !os(watchOS)
import Foundation

public struct ArtifactRecord: Identifiable, Equatable, Codable, Sendable {
    public var id: String
    public var path: String
    public var kind: String
    public var contentHash: String
    public var shippable: Bool
    public var producer: String
    public var provenance: String
    public var trustLabel: String
    public var createdAt: String
    public var version: Int
    public var updatedAt: String
    public var sessionId: String
    public var content: String?

    public init(
        id: String,
        path: String,
        kind: String,
        contentHash: String,
        shippable: Bool,
        producer: String,
        provenance: String,
        trustLabel: String,
        createdAt: String,
        version: Int,
        updatedAt: String,
        sessionId: String,
        content: String? = nil
    ) {
        self.id = id
        self.path = path
        self.kind = kind
        self.contentHash = contentHash
        self.shippable = shippable
        self.producer = producer
        self.provenance = provenance
        self.trustLabel = trustLabel
        self.createdAt = createdAt
        self.version = version
        self.updatedAt = updatedAt
        self.sessionId = sessionId
        self.content = content
    }
}

/// How an artifact's content is previewed. Only `html` content runs, so it belongs in a sandbox.
public enum ArtifactPreviewKind: Equatable, Sendable {
    case markdown, diff, html, text

    /// - Parameter kind: the engine's artifact kind; one it does not know shows as plain text.
    public init(artifactKind kind: String) {
        switch kind {
        case "markdown", "plan": self = .markdown
        case "diff": self = .diff
        case "html-preview": self = .html
        default: self = .text
        }
    }
}

extension ArtifactRecord {
    public var previewKind: ArtifactPreviewKind { ArtifactPreviewKind(artifactKind: kind) }

    public static let transcriptToolNames: Set<String> = ["artifact_create", "artifact_update"]

    public static func fromToolResult(toolName: String, output: String) -> ArtifactRecord? {
        guard transcriptToolNames.contains(toolName) else { return nil }
        let json = output.components(separatedBy: .newlines).filter {
            !$0.hasPrefix("<\(AgentClient.configuration.untrustedContextTag) ") && $0 != "</\(AgentClient.configuration.untrustedContextTag)>"
        }.joined(separator: "\n")
        guard let data = json.data(using: .utf8) else { return nil }
        return try? JSONDecoder().decode(ArtifactRecord.self, from: data)
    }
}
#endif
