import Foundation

public struct ResponseDocument: Sendable, Equatable {
    public let id: String
    public let revision: UInt64
    public let canonicalText: String
    public let blocks: [ResponseBlock]

    public init(id: String, revision: UInt64, canonicalText: String, blocks: [ResponseBlock]) {
        self.id = id
        self.revision = revision
        self.canonicalText = canonicalText
        self.blocks = blocks
    }

    /// Whether any of its text holds a heading.
    public var hasHeading: Bool {
        blocks.contains { block in
            guard case .text(let text) = block.content else { return false }
            return text.elements.contains { element in
                if case .heading = element { return true }
                return false
            }
        }
    }
}

public struct ResponseBlock: Sendable, Equatable {
    public let id: String
    public let fallbackText: String
    public let content: ResponseContent

    public init(id: String, fallbackText: String, content: ResponseContent) {
        self.id = id
        self.fallbackText = fallbackText
        self.content = content
    }
}

public enum ResponseContent: Sendable, Equatable {
    case text(TextDocument)
    case rows([DisplayRow])
    case notice(DisplayNotice)
    case receipt(DisplayReceipt)
}

public struct DisplayRow: Sendable, Equatable, Identifiable {
    public let id: String
    public let title: String
    public let detail: String?
    public let status: String?

    public init(id: String, title: String, detail: String?, status: String?) {
        self.id = id
        self.title = title
        self.detail = detail
        self.status = status
    }
}

public struct DisplayTable: Sendable, Equatable {
    public let headers: [String]
    public let rows: [[String]]

    public init(headers: [String], rows: [[String]]) {
        self.headers = headers
        self.rows = rows
    }
}

public struct DisplayNotice: Sendable, Equatable {
    public enum Tone: Sendable, Equatable { case info, warning, problem }
    public let tone: Tone
    public let message: String

    public init(tone: Tone, message: String) {
        self.tone = tone
        self.message = message
    }
}

public struct DisplayReceipt: Sendable, Equatable {
    public let operation: String
    public let destination: String
    public let state: String
    public let detail: String?

    public init(operation: String, destination: String, state: String, detail: String?) {
        self.operation = operation
        self.destination = destination
        self.state = state
        self.detail = detail
    }
}

/// How a status or a receipt reads. The host gives each its colour.
public enum DisplayTone: Sendable, Equatable {
    case ok, info, warning, problem, idle

    /// Reads a free status text by the words in it.
    public init(status: String) {
        let word = status.lowercased()
        func has(_ words: String...) -> Bool { words.contains { word.contains($0) } }
        if has("offline", "unavailable") {
            self = .idle
        } else if has("refused", "failed") {
            self = .problem
        } else if has("online", "nearby", "direct") {
            self = .ok
        } else if has("relay") {
            self = .info
        } else if has("busy", "connecting", "checking") {
            self = .warning
        } else {
            self = .idle
        }
    }

    /// Reads the state of a receipt.
    public init(receipt state: String) {
        self = switch state.lowercased() {
        case "delivered": .ok
        case "sent": .info
        case "queued", "held", "unknown", "uncertain": .warning
        case "refused", "unsupported", "failed": .problem
        default: .idle
        }
    }
}
