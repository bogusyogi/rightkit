import Foundation

public enum TranscriptEngineTag: String, Codable, Equatable, Sendable {
    case localModel = "local_model"
}

public struct DisplayTranscript: Identifiable, Equatable, Sendable {
    public let id: UUID
    public let text: String
    public let createdAt: Date
    public let dogfoodSessionID: String?
    public let engine: TranscriptEngineTag?

    public init(
        id: UUID = UUID(),
        text: String,
        createdAt: Date,
        dogfoodSessionID: String? = nil,
        engine: TranscriptEngineTag? = nil
    ) {
        self.id = id
        self.text = text
        self.createdAt = createdAt
        self.dogfoodSessionID = dogfoodSessionID
        self.engine = engine
    }
}

public struct TranscriptLedgerRecord: Codable, Equatable, Sendable {
    public let id: UUID
    public let rawText: String
    public let createdAt: Date
    public let dogfoodSessionID: String?
    public let engine: TranscriptEngineTag?

    public init(
        id: UUID = UUID(),
        rawText: String,
        createdAt: Date,
        dogfoodSessionID: String? = nil,
        engine: TranscriptEngineTag? = nil
    ) {
        self.id = id
        self.rawText = rawText
        self.createdAt = createdAt
        self.dogfoodSessionID = dogfoodSessionID
        self.engine = engine
    }
}

public struct TranscriptTombstone: Codable, Equatable, Sendable {
    public let id: UUID
    public var deletedAt: Date
    public var remoteRecordNames: [String]

    public init(id: UUID, deletedAt: Date, remoteRecordNames: [String]) {
        self.id = id
        self.deletedAt = deletedAt
        self.remoteRecordNames = remoteRecordNames
    }
}
