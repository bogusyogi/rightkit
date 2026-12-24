#if os(macOS)
import Foundation
import RightKitSystem

/// The `claude` commands of a host's bundled command line tool and the JSON they answer with.
public struct RightKitClaudeCLI: Sendable {
    private let executable: @Sendable () -> URL
    private let environment: @Sendable () -> [String: String]

    public init(executable: @escaping @Sendable () -> URL,
                environment: @escaping @Sendable () -> [String: String]) {
        self.executable = executable
        self.environment = environment
    }

    public func runKeepingError(_ arguments: [String], timeout: TimeInterval) -> (ok: Bool, data: Data)? {
        RightKitHelperProcess.run(executable: executable(), arguments: arguments,
                                  environment: environment(), timeout: timeout)
    }

    /// The output of a command that succeeded.
    public func run(_ arguments: [String], timeout: TimeInterval) -> Data? {
        runKeepingError(arguments, timeout: timeout).flatMap { $0.ok ? $0.data : nil }
    }

    public func launchDetached(_ arguments: [String]) throws {
        _ = try RightKitHelperProcess.launchDetached(executable: executable(), arguments: arguments,
                                                     environment: environment())
    }

    public func accounts(timeout: TimeInterval = 60) -> Data? {
        run(["claude", "accounts", "--json"], timeout: timeout)
    }

    public func accountIDs() -> Set<String>? {
        guard let accounts = object(accounts(timeout: 30))?["accounts"] as? [[String: Any]] else { return nil }
        return Set(accounts.compactMap { $0["id"] as? String })
    }

    /// Mirrors chat records once; answers how many were copied.
    public func mirrorOnce() -> Int? {
        let mirror = object(run(["claude", "mirror", "--json"], timeout: 120))?["mirror"] as? [String: Any]
        return mirror?["copied"] as? Int
    }

    /// Syncs the accounts' chats; answers how many files changed.
    public func syncRestartOnce() -> Int? {
        let result = object(run(["claude", "sync", "--apply", "--json"], timeout: 180))?["result"] as? [String: Any]
        return result?["files_changed"] as? Int
    }

    public func remember() {
        _ = run(["claude", "remember", "--json"], timeout: 30)
    }

    public static let reopenArguments = ["claude", "reopen", "--json"]

    private func object(_ data: Data?) -> [String: Any]? {
        data.flatMap { (try? JSONSerialization.jsonObject(with: $0)) as? [String: Any] }
    }
}
#endif
