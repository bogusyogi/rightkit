import Foundation

/// A JSON value whose shape a memory service decides, decoded without a fixed schema.
public enum MemoryJSON: Decodable, Sendable {
    case null
    case bool(Bool)
    case number(Double)
    case string(String)
    case array([MemoryJSON])
    case object([String: MemoryJSON])

    public init(from decoder: Decoder) throws {
        let container = try decoder.singleValueContainer()
        if container.decodeNil() {
            self = .null
        } else if let flag = try? container.decode(Bool.self) {
            self = .bool(flag)
        } else if let number = try? container.decode(Double.self) {
            self = .number(number)
        } else if let text = try? container.decode(String.self) {
            self = .string(text)
        } else if let items = try? container.decode([MemoryJSON].self) {
            self = .array(items)
        } else {
            self = .object(try container.decode([String: MemoryJSON].self))
        }
    }

    /// A single-line JSON-like rendering with object keys sorted.
    public var compact: String {
        switch self {
        case .null: return "null"
        case .bool(let flag): return flag ? "true" : "false"
        case .number(let number): return memoryNumberString(number)
        case .string(let text): return "\"\(text)\""
        case .array(let items): return "[" + items.map(\.compact).joined(separator: ",") + "]"
        case .object(let dict):
            let pairs = dict.sorted { $0.key < $1.key }.map { "\"\($0.key)\":\($0.value.compact)" }
            return "{" + pairs.joined(separator: ",") + "}"
        }
    }
}

/// Whether a decoded JSON value counts as set: null, false, zero and empty text are not.
public func memoryTruthy(_ value: MemoryJSON?) -> Bool {
    switch value {
    case nil, .null?: return false
    case .bool(let flag)?: return flag
    case .number(let number)?: return number != 0
    case .string(let text)?: return !text.isEmpty
    default: return true
    }
}

/// Integral values print without a fraction; other values print with Swift's default text.
public func memoryNumberString(_ value: Double) -> String {
    if value == value.rounded(), abs(value) < 1e15 { return String(Int(value)) }
    return String(value)
}

public struct MemoryAvailability: Decodable, Sendable {
    public let state: String
    public let reason: String
}

public struct MemoryStatus: Decodable, Sendable {
    public let state: String
    public let running: Bool
    public let pid: Double?
    public let uptimeSecs: Double?
    public let model: MemoryJSON?
    public let availability: MemoryAvailability?
    public let lastError: String?
    public let health: String
    public let healthError: String?
}

public struct MemoryProject: Decodable, Sendable {
    public let root: MemoryJSON?
    public let generationId: MemoryJSON?
    public let complete: MemoryJSON?
    public let eventSequence: MemoryJSON?
    public let lastEvent: MemoryJSON?
}

public struct MemoryAnswerLabel: Decodable, Sendable {
    public let completeness: String?
    public let coverage: String?
    public let freshness: String?
}

public struct MemorySensorKey: Decodable, Sendable {
    public let language: String?
    public let state: String?
    public let tier: String?
    public let lastResult: String?
}

public struct MemorySensors: Decodable, Sendable {
    public let resident: Bool?
    public let compileControl: String?
    public let keys: [MemorySensorKey]?
}

public struct MemoryRootCondition: Decodable, Sendable {
    public let conditionId: String?
    public let workId: String?
    public let path: String?
    public let line: Double?
    public let code: String?
    public let message: String?
}

public struct MemoryRootConditions: Decodable, Sendable {
    public let open: Double?
    public let items: [MemoryRootCondition]?
    public let store: String?
    public let error: String?
}

public struct MemoryRoot: Decodable, Sendable {
    public let root: String
    public let generationId: MemoryJSON?
    public let state: String?
    public let answerLabel: MemoryAnswerLabel?
    public let sensors: MemorySensors?
    public let conditions: MemoryRootConditions?
}

public struct MemoryCoverageReport: Decodable, Sendable {
    public let roots: [MemoryRoot]?
}

public struct MemoryFreshness: Decodable, Sendable {
    public let coverageReport: MemoryCoverageReport?
    public let projects: [MemoryProject]
    public let watcherState: MemoryJSON?
    public let coverage: MemoryJSON?
    public let freshness: MemoryJSON?
    public let reason: String?
}

public struct MemoryLogs: Decodable, Sendable {
    public let lines: [String]
    public let count: Int
    public let truncated: Bool
    public let available: Bool
}

public struct MemoryNote: Decodable, Sendable {
    public let id: MemoryJSON?
    public let ts: Double?
    public let title: String?
    public let repository: String?
}

public struct MemoryNoteList: Decodable, Sendable {
    public let available: Bool
    public let reason: String?
    public let count: Int
    public let notes: [MemoryNote]
}

public struct MemoryContextLast: Decodable, Sendable {
    public let event: MemoryJSON?
    public let harness: MemoryJSON?
    public let state: MemoryJSON?
    public let ts: Double?
}

public struct MemoryContext: Decodable, Sendable {
    public let available: Bool
    public let reason: String?
    public let receipts: Int
    public let byState: [String: Int]
    public let byEvent: [String: Int]
    public let sessions: Int
    public let last: MemoryContextLast?
    public let recent: [MemoryInjection]?
}

public struct MemoryInjection: Decodable, Sendable {
    public let event: MemoryJSON?
    public let harness: MemoryJSON?
    public let session: MemoryJSON?
    public let state: MemoryJSON?
    public let ts: Double?
}

public struct MemoryLogsParams: Encodable, Sendable {
    public let lines: Int

    public init(lines: Int) {
        self.lines = lines
    }
}

public struct MemoryNotesParams: Encodable, Sendable {
    public let limit: Int

    public init(limit: Int) {
        self.limit = limit
    }
}

public struct MemoryReviewDecision: Decodable, Sendable {
    public let decision: String
    public let reason: String?
    public let correctedContent: String?
    public let decidedAtMs: Double?
}

public struct MemoryReviewItem: Decodable, Sendable, Identifiable {
    public let id: String
    public let scope: MemoryJSON?
    public let tier: MemoryJSON?
    public let name: MemoryJSON?
    public let created: MemoryJSON?
    public let producer: MemoryJSON?
    public let accessCount: MemoryJSON?
    public let content: String
    public let additionalSourceBodies: [String]?
    public let reviewedLineSha256: String?
    public let problem: String?
    public let decision: MemoryReviewDecision?
}

public struct MemoryReviewList: Decodable, Sendable {
    public let available: Bool
    public let reason: String?
    public let input: String?
    public let sidecar: String?
    public let total: Int
    public let keep: Int?
    public let correct: Int?
    public let drop: Int?
    public let undecided: Int?
    public let tombstones: Int?
    public let importAllowed: Bool?
    public let importNote: String?
    public let items: [MemoryReviewItem]
}

public struct MemoryReviewSkipped: Decodable, Sendable {
    public let id: String
    public let reason: String
}

public struct MemoryReviewPrepared: Decodable, Sendable {
    public let output: String
    public let written: Int
    public let tombstones: Int?
    public let keep: Int
    public let correct: Int
    public let drop: Int
    public let undecided: Int
    public let skipped: [MemoryReviewSkipped]
}

public struct MemoryReviewDecideParams: Encodable, Sendable {
    public let id: String
    public let decision: String
    public let reason: String?
    public let corrected: String?
    public let reviewedLineSha256: String?

    public init(id: String, decision: String, reason: String?, corrected: String?, reviewedLineSha256: String?) {
        self.id = id
        self.decision = decision
        self.reason = reason
        self.corrected = corrected
        self.reviewedLineSha256 = reviewedLineSha256
    }
}
