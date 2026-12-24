#if os(macOS)
import Foundation
import RightKitAgentSessions
import RightKitSystem

/// Runs `claude /usage` in a folder of its own, so the run leaves no session in the user's projects.
public struct ClaudeUsageCommand: Sendable {
    private let binary: URL
    private let scratch: URL
    private let log: UsageLog

    private static let timeout: TimeInterval = 20

    private static let arguments = ["--print", "--no-session-persistence", "--strict-mcp-config", "/usage"]

    /// The runs in progress. A session monitor leaves them out.
    public static var runningPIDs: Set<Int32> { running.all }
    private static let running = PIDRegistry()

    private final class PIDRegistry: @unchecked Sendable {
        private let lock = NSLock()
        private var pids: Set<Int32> = []
        var all: Set<Int32> { lock.lock(); defer { lock.unlock() }; return pids }
        func insert(_ pid: Int32) { lock.lock(); pids.insert(pid); lock.unlock() }
        func remove(_ pid: Int32) { lock.lock(); pids.remove(pid); lock.unlock() }
    }

    private static let homeDirectories = [
        ".local/bin",
        ".claude/local",
        ".bun/bin",
        ".volta/bin",
        "Library/pnpm",
        ".npm-global/bin"
    ]

    /// - Parameter scratch: the folder to run in; made when missing.
    public static func locate(home: URL, scratch: URL, log: UsageLog) -> ClaudeUsageCommand? {
        guard let found = RightKitToolLocator.find("claude", home: home, homeDirectories: homeDirectories)
        else { return nil }
        return ClaudeUsageCommand(binary: found, scratch: scratch, log: log)
    }

    func read(profile: RightKitClaudeProfile, now: Date, wording: ClaudeUsageWording,
              health: UsageSourceHealth) async throws -> (windows: [UsageLimitWindow], plan: String?) {
        let text = try await withCheckedThrowingContinuation { continuation in
            DispatchQueue.global(qos: .utility).async {
                continuation.resume(with: Result { try self.run(profile) })
            }
        }
        return (try Self.parse(text, now: now, wording: wording, health: health), ClaudeUsageText.plan(in: text))
    }

    private func run(_ profile: RightKitClaudeProfile) throws -> String {
        try FileManager.default.createDirectory(at: scratch, withIntermediateDirectories: true)

        var environment = ProcessInfo.processInfo.environment
        if profile.slug != nil {
            environment["CLAUDE_CONFIG_DIR"] = profile.configDirectory.path
        }
        environment["PWD"] = scratch.path

        let (status, data) = try RightKitHelperProcess.capture(
            executable: binary, arguments: Self.arguments, environment: environment,
            currentDirectory: scratch, timeout: Self.timeout,
            onStart: { Self.running.insert($0) }, onEnd: { Self.running.remove($0) })

        guard status == 0 else {
            log.write(.debug, "claude /usage exited \(status)")
            throw UsageSourceError.needsAuth
        }
        guard let text = String(data: data, encoding: .utf8), !text.isEmpty else {
            throw UsageSourceError.badResponse(status: 0)
        }
        return text
    }

    private static func parse(_ text: String, now: Date, wording: ClaudeUsageWording,
                              health: UsageSourceHealth) throws -> [UsageLimitWindow] {
        let windows = ClaudeUsageText.lines(in: text, now: now).map { line in
            UsageLimitWindow(
                id: line.kind,
                label: wording.row(line.kind),
                usedFraction: line.percent / 100,
                resetsAt: line.resetsAt,
                duration: ClaudeUsageResponse.duration(forKind: line.kind)
            )
        }

        guard windows.contains(where: { $0.id == "session" }) else {
            health.noteFailure(.cli)
            throw UsageSourceError.badResponse(status: 0)
        }
        health.noteSuccess(.cli)
        return windows.sorted(by: ClaudeUsageResponse.displayOrder)
    }
}
#endif
