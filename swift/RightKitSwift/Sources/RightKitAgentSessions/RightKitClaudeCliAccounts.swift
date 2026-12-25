#if os(macOS)
import Foundation

/// The folder of Claude Code sign-ins the engine keeps, as `rightkit-ai-accounts` lays it out: one folder
/// per account in `accounts`, and the name of the one in use in `active`.
public enum RightKitClaudeCliAccounts {
    /// The account names and the active one; nil when there are none.
    public static func published(in root: URL) -> [String: Any]? {
        let names = ((try? FileManager.default.contentsOfDirectory(
            atPath: root.appendingPathComponent("accounts").path)) ?? [])
            .filter { !$0.hasPrefix(".") }
            .sorted()
        guard !names.isEmpty else { return nil }
        let active = (try? String(contentsOf: root.appendingPathComponent("active"), encoding: .utf8))?
            .trimmingCharacters(in: .whitespacesAndNewlines)
        var out: [String: Any] = ["accounts": names]
        if let active, names.contains(active) { out["active"] = active }
        return out
    }
}
#endif
