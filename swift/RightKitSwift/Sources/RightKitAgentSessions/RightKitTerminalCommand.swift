#if os(macOS)
import AppKit
import RightKitSystem

/// Runs a command in a new window of the terminal the person has: Ghostty, iTerm2 or Terminal, in that order.
public enum RightKitTerminalCommand {
    private static let terminals = ["com.mitchellh.ghostty", "com.googlecode.iterm2", "com.apple.Terminal"]

    /// False when no window opened. The first run waits for the person to allow the automation.
    @MainActor
    public static func run(_ command: String) async -> Bool {
        let terminal = terminals.first { NSWorkspace.shared.urlForApplication(withBundleIdentifier: $0) != nil }
        return await RightKitBoundedProcess.run(
            executable: URL(fileURLWithPath: "/usr/bin/osascript"),
            arguments: ["-e", script(command, terminal: terminal)],
            timeout: .infinity, drainWait: 0).status == 0
    }

    static func script(_ command: String, terminal: String?) -> String {
        let text = RightKitTerminalTabFocus.appleScriptEscaped(command)
        switch terminal {
        case "com.mitchellh.ghostty":
            return """
            tell application "Ghostty"
                activate
                set w to new window
                set t to missing value
                repeat 50 times
                    try
                        set t to focused terminal of selected tab of w
                        exit repeat
                    end try
                    delay 0.1
                end repeat
                if t is missing value then error "Ghostty opened no terminal"
                input text "\(text)" to t
                send key "enter" to t
            end tell
            """
        case "com.googlecode.iterm2":
            return """
            tell application "iTerm2"
                activate
                set w to (create window with default profile)
                tell current session of w to write text "\(text)"
            end tell
            """
        default:
            return "tell application \"Terminal\"\nactivate\ndo script \"\(text)\"\nend tell"
        }
    }
}
#endif
