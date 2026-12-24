#if os(macOS)
import Foundation

extension RightKitClaudeDesktopSessionIndex {
    /// Claude Desktop's data folder under a user's home folder.
    public static func supportFolder(home: URL) -> URL {
        home.appendingPathComponent("Library/Application Support/Claude", isDirectory: true)
    }

    /// Where Claude Desktop keeps its session records under a user's home folder.
    public static func sessionsFolder(home: URL) -> URL {
        supportFolder(home: home).appendingPathComponent("claude-code-sessions", isDirectory: true)
    }
}

extension RightKitClaudeSessionOwnership {
    /// Gives each monitor its ownership, in the order of `profiles`. With one monitor there is nothing to
    /// decide between, so it is left alone and neither `profiles` nor `home` is asked for. Returns how many
    /// profiles name an account, or nil when nothing was assigned.
    @MainActor
    @discardableResult
    public static func assign(
        to monitors: [RightKitClaudeSessionMonitor],
        profiles: @autoclosure () -> [(id: String, sessions: URL, projects: URL, account: String?)],
        home: @autoclosure () -> URL,
        isShown: @escaping (String) -> Bool
    ) -> Int? {
        guard monitors.count > 1 else { return nil }
        let index = RightKitClaudeDesktopSessionIndex(
            root: RightKitClaudeDesktopSessionIndex.sessionsFolder(home: home()))
        let owners = each(of: profiles(), index: index, isShown: isShown)
        for (monitor, ownership) in zip(monitors, owners) { monitor.ownership = ownership }
        return owners.first?.accounts.count ?? 0
    }
}
#endif
