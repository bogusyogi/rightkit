/// Which argument sums up a tool call on one row.
enum ToolInputSummary {
    /// The keys to try, in order, for the tool with this true name. Only a shell tool is summed up
    /// by its `command`: on any other tool that key is text the model added and the tool ignores.
    static func keys(for toolName: String) -> [String] {
        let isShell = ["shell", "powershell", "bash"].contains(toolName.lowercased())
        return isShell ? ["command"] : ["file_path", "path", "query", "url"]
    }
}
