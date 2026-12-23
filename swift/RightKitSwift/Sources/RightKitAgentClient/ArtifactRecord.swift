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

extension ArtifactRecord {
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
