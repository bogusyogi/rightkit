#if !os(watchOS)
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
            for key in ToolInputSummary.keys(for: name) {
                if let value = object[key] as? String, !value.isEmpty { return value }
            }
        }
        let flat = input.replacingOccurrences(of: "\n", with: " ")
        return flat.isEmpty ? nil : flat
    }
}

/// What a tool call is, for titling and iconing sub-agent and MCP work.
public enum ToolActivityKind: Equatable, Sendable {
    case subagent, mcpListTools, mcpCall, mcpListResources, mcpReadResource, other
}

/// The host's words for each kind of sub-agent and MCP call.
public struct ToolActivityTitles: Sendable {
    public var subagent: @Sendable (_ role: String?) -> String
    public var mcpListTools: String
    public var mcpCall: String
    public var mcpListResources: String
    public var mcpReadResource: String

    public init(
        subagent: @escaping @Sendable (_ role: String?) -> String,
        mcpListTools: String,
        mcpCall: String,
        mcpListResources: String,
        mcpReadResource: String
    ) {
        self.subagent = subagent
        self.mcpListTools = mcpListTools
        self.mcpCall = mcpCall
        self.mcpListResources = mcpListResources
        self.mcpReadResource = mcpReadResource
    }
}

extension ToolActivity {
    public var kind: ToolActivityKind {
        switch name {
        case "spawn_subagent": return .subagent
        case "list_mcp_tools": return .mcpListTools
        case "mcp_call": return .mcpCall
        case "list_mcp_resources": return .mcpListResources
        case "read_mcp_resource": return .mcpReadResource
        default: return .other
        }
    }

    /// The host's title for this call, or the tool's own name for any other tool.
    public func title(_ titles: ToolActivityTitles) -> String {
        switch kind {
        case .subagent: return titles.subagent(subagentProgress?.role)
        case .mcpListTools: return titles.mcpListTools
        case .mcpCall: return titles.mcpCall
        case .mcpListResources: return titles.mcpListResources
        case .mcpReadResource: return titles.mcpReadResource
        case .other: return name
        }
    }
}

extension SubagentProgress {
    /// "spent / budget", spend alone, or the host's wording of a budget with nothing spent yet.
    public func spendSummary(budgetOnly: (_ budget: String) -> String) -> String? {
        if let spent = spentDisplay {
            return spent + (budgetDisplay.map { " / \($0)" } ?? "")
        }
        return budgetDisplay.map(budgetOnly)
    }
}
#endif
