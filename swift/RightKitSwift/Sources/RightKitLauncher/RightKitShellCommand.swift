#if os(macOS)
import Foundation
import RightKitSystem

/// Runs one line in the login shell and reports what it printed as a single text.
public enum RightKitShellCommand {
    public struct Words: Sendable {
        public let couldNotStart: @Sendable (_ reason: String) -> String
        public let exited: @Sendable (_ status: Int32) -> String
        public let noOutput: String

        public init(couldNotStart: @escaping @Sendable (String) -> String,
                    exited: @escaping @Sendable (Int32) -> String, noOutput: String) {
            self.couldNotStart = couldNotStart
            self.exited = exited
            self.noOutput = noOutput
        }
    }

    public static func report(_ result: RightKitProcessResult, words: Words) -> String {
        if let reason = result.launchError { return words.couldNotStart(reason) }
        var text = [result.stdout, result.stderr]
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }
            .joined(separator: "\n\n")
        if result.status != 0 {
            text += (text.isEmpty ? "" : "\n\n") + words.exited(result.status)
        }
        return text.isEmpty ? words.noOutput : text
    }

    /// At `timeout` the shell is asked to terminate, and is force-killed only when `killAfter` is set.
    public static func run(_ command: String, timeout: TimeInterval = 30, killAfter: TimeInterval? = nil,
                           words: Words,
                           completion: @escaping @MainActor @Sendable (String) -> Void) {
        DispatchQueue.global(qos: .userInitiated).async {
            let result: RightKitProcessResult = RightKitBoundedProcess.run(
                executable: URL(fileURLWithPath: "/bin/zsh"), arguments: ["-lc", command], timeout: timeout,
                killAfter: killAfter)
            let text = report(result, words: words)
            DispatchQueue.main.async { MainActor.assumeIsolated { completion(text) } }
        }
    }
}
#endif
