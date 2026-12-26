#if !os(watchOS)
import Foundation

public enum ToolInteractions {
    public enum ToolCallStatus: Equatable, Codable, Sendable {
        case streamingInput
        case running
        case succeeded
        case failed(String)


        public var isTerminal: Bool {
            switch self {
            case .streamingInput, .running: return false
            case .succeeded, .failed: return true
            }
        }
    }

    public struct ToolCall: Equatable, Codable, Sendable, Identifiable {
        public var id: String
        public var name: String
        public var input: String
        public var output: String
        public var status: ToolCallStatus
        public var subagentProgress: SubagentProgress?

        public init(
            id: String,
            name: String,
            input: String = "",
            output: String = "",
            status: ToolCallStatus = .streamingInput,
            subagentProgress: SubagentProgress? = nil
        ) {
            self.id = id
            self.name = name
            self.input = input
            self.output = output
            self.status = status
            self.subagentProgress = subagentProgress
        }

        public static let alwaysSurfacedToolNames: Set<String> = [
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
                    if let value = object[key] as? String, !value.isEmpty {
                        return value
                    }
                }
            }
            let flat = input.replacingOccurrences(of: "\n", with: " ")
            return flat.isEmpty ? nil : flat
        }
    }

}
#endif
