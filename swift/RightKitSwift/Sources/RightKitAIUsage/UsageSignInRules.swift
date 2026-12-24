import Foundation
import RightKitAgentSessions

/// What a person has to do to sign a source in. The host words it.
public enum UsageSignInInstruction: Equatable, Sendable {
    case signIn(name: String)
    case signInWithApp(name: String)
    /// The app has to be running for the account to be read.
    case keepAppRunning(name: String)
    case guidance(String)
    /// The command-line tool is missing; signing in opens its install page.
    case installTool(name: String)
    /// The command opens the browser and saves the session that is read.
    case browserCommand(String)
    /// The command opens the tool, where the person signs in.
    case terminalCommand(String)
}

extension UsageSignInRoute {
    /// `mustRun` names the apps that are read only while they run.
    public func instruction(mustRun: Set<String>, isInstalled: (_ command: String) -> Bool) -> UsageSignInInstruction {
        switch self {
        case .modal(let name): return .signIn(name: name)
        case .openApp(_, let name):
            return mustRun.contains(name) ? .keepAppRunning(name: name) : .signInWithApp(name: name)
        case .guidance(let text): return .guidance(text)
        case .command(let command, let name, _):
            guard isInstalled(command) else { return .installTool(name: name) }
            return command.hasSuffix("login") ? .browserCommand(command) : .terminalCommand(command)
        }
    }
}

extension ClaudeUsageWording {
    /// The row of a window kind the host has no words for, named from the kind itself.
    public static func unnamedRow(_ kind: String, weekly: (_ name: String) -> String) -> String {
        let name = kind
            .replacingOccurrences(of: "weekly_", with: "")
            .replacingOccurrences(of: "_", with: " ")
            .capitalized
        return kind.hasPrefix("weekly_") ? weekly(name) : name
    }
}

#if os(macOS)
extension RightKitClaudeProfile {
    /// Every profile signs in by its own command, with `auth login`.
    public func signInRoute(name: String) -> UsageSignInRoute {
        .command("\(signInCommand) auth login", name: name,
                 install: URL(string: "https://docs.claude.com/en/docs/claude-code/setup"))
    }
}

extension RightKitCodexProfile {
    /// The default profile signs in through the Codex app, another one by its own command.
    public func signInRoute(name: String) -> UsageSignInRoute {
        slug == nil
            ? .openApp(bundleID: "com.openai.codex", name: "Codex")
            : .command(signInCommand, name: name, install: URL(string: "https://developers.openai.com/codex/cli"))
    }
}
#endif
