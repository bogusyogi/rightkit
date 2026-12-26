#if !os(watchOS)
/// Which argument sums up a tool call on one row.
enum ToolInputSummary {
    /// The keys to try, in order, for the tool with this true name. A tool with a known argument is
    /// summed up by that one alone: any other key is text the model added and the tool ignores.
    static func keys(for toolName: String) -> [String] {
        switch toolName {
        case "shell", "powershell", "Bash", "bash":
            return ["command"]
        case "read_file", "write_file", "edit_file", "multi_edit":
            return ["path"]
        case "Read", "Write", "Edit", "MultiEdit":
            return ["file_path"]
        case "apply_patch", "mcp_call":
            return []
        default:
            return ["file_path", "path", "query", "url"]
        }
    }
}
#endif
