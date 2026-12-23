import Foundation

public enum ToolActivityStatus: Equatable, Codable, Sendable {
    case running
    case succeeded
    case failed(String)
}

public enum ToolActivityTransition: Equatable, Sendable {
    case started(name: String, input: String)
    case succeeded(output: String)
    case failed(message: String, output: String)
    case progressed(SubagentProgress)
}

public struct SubagentProgress: Equatable, Codable, Sendable {
    public var role: String
    public var iterationsUsed: Int?
    public var maxIterations: Int?
    public var spentMicroUsd: UInt64?
    public var budgetMicroUsd: UInt64?
    public var childAgentId: String?

    public init(
        role: String,
        iterationsUsed: Int? = nil,
        maxIterations: Int? = nil,
        spentMicroUsd: UInt64? = nil,
        budgetMicroUsd: UInt64? = nil,
        childAgentId: String? = nil
    ) {
        self.role = role
        self.iterationsUsed = iterationsUsed
        self.maxIterations = maxIterations
        self.spentMicroUsd = spentMicroUsd
        self.budgetMicroUsd = budgetMicroUsd
        self.childAgentId = childAgentId
    }

    public var spentDisplay: String? {
        guard let spentMicroUsd else { return nil }
        return String(format: "$%.4f", Double(spentMicroUsd) / 1_000_000)
    }

    public var budgetDisplay: String? {
        guard let budgetMicroUsd else { return nil }
        return String(format: "$%.4f", Double(budgetMicroUsd) / 1_000_000)
    }

    public var iterationsDisplay: String? {
        guard let iterationsUsed else { return nil }
        if let maxIterations { return "\(iterationsUsed)/\(maxIterations)" }
        return "\(iterationsUsed)"
    }
}

public struct ToolActivity: Equatable, Codable, Sendable, Identifiable {
    public let id: String
    public var name: String
    public var input: String
    public var output: String
    public var status: ToolActivityStatus
    public var subagentProgress: SubagentProgress?

    public init(
        id: String,
        name: String,
        input: String = "",
        output: String = "",
        status: ToolActivityStatus = .running,
        subagentProgress: SubagentProgress? = nil
    ) {
        self.id = id
        self.name = name
        self.input = input
        self.output = output
        self.status = status
        self.subagentProgress = subagentProgress
    }

    public mutating func apply(_ transition: ToolActivityTransition) {
        switch transition {
        case .started(let name, let input):
            self.name = name
            self.input = input
            self.output = ""
            self.status = .running
        case .succeeded(let output):
            self.output = output
            self.status = .succeeded
        case .failed(let message, let output):
            self.output = output
            self.status = .failed(message)
        case .progressed(let progress):
            self.subagentProgress = progress
        }
    }

    public var isSubagentOrMcp: Bool {
        Self.subagentAndMcpToolNames.contains(name)
    }

    public static let subagentAndMcpToolNames: Set<String> = [
        "spawn_subagent",
        "list_mcp_tools",
        "mcp_call",
        "list_mcp_resources",
        "read_mcp_resource"
    ]

    public var inputSummary: String? {
        guard !input.isEmpty else { return nil }
        if let data = input.data(using: .utf8),
           let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any] {
            for key in ["command", "file_path", "path", "query", "url"] {
                if let value = object[key] as? String, !value.isEmpty { return value }
            }
        }
        let flat = input.replacingOccurrences(of: "\n", with: " ")
        return flat.isEmpty ? nil : flat
    }
}
