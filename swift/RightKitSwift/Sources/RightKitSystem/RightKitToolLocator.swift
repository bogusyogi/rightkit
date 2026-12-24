#if os(macOS)
import Foundation
import os

/// Finds a command-line tool where per-user and package-manager installs put it, without a shell.
public enum RightKitToolLocator {
    public static func find(
        _ name: String, home: URL, root: URL = URL(fileURLWithPath: "/"),
        homeDirectories: [String], systemDirectories: [String] = ["opt/homebrew/bin", "usr/local/bin"],
        fileManager: FileManager = .default
    ) -> URL? {
        let versions = home.appendingPathComponent(".nvm/versions/node")
        let nodeVersions = ((try? fileManager.contentsOfDirectory(atPath: versions.path)) ?? [])
            .sorted { $0.compare($1, options: .numeric) == .orderedDescending }
            .map { versions.appendingPathComponent($0).appendingPathComponent("bin") }
        let directories = homeDirectories.map { home.appendingPathComponent($0) }
            + nodeVersions
            + systemDirectories.map { root.appendingPathComponent($0) }
        return directories.map { $0.appendingPathComponent(name) }
            .first { fileManager.isExecutableFile(atPath: $0.path) }
    }

    private static let installed = OSAllocatedUnfairLock(initialState: [String: RightKitTimedValue<Bool>]())

    /// Whether the tool a shell command starts with is installed, leading `NAME=value` words skipped. Looks
    /// in the usual install folders and `PATH`, then asks the login shell for up to three seconds. The
    /// answer holds for a minute. Blocking.
    public static func isInstalled(command: String, home: String) -> Bool {
        let words = command.split(separator: " ").map(String.init)
        guard let binary = words.first(where: { !$0.contains("=") }) else { return false }
        var known = installed.withLock { $0[binary] } ?? RightKitTimedValue()
        let found = known.value(lifetime: 60) { onDisk(binary, home: home) || loginShellFinds(binary) }
        installed.withLock { [known] in $0[binary] = known }
        return found
    }

    private static func onDisk(_ binary: String, home: String) -> Bool {
        var dirs = ["/opt/homebrew/bin", "/usr/local/bin", "\(home)/.local/bin", "\(home)/.npm-global/bin",
                    "\(home)/.bun/bin", "\(home)/.cargo/bin", "\(home)/.grok/bin", "/usr/bin"]
        dirs += (ProcessInfo.processInfo.environment["PATH"] ?? "").split(separator: ":").map(String.init)
        return dirs.contains { FileManager.default.isExecutableFile(atPath: "\($0)/\(binary)") }
    }

    /// The name goes to the shell as an argument, never as part of the script: it can come from a folder
    /// name, and a name such as `$(…)` would run.
    private static func loginShellFinds(_ binary: String) -> Bool {
        let result = RightKitBoundedProcess.run(
            executable: URL(fileURLWithPath: "/bin/zsh"),
            arguments: ["-lc", "command -v -- \"$1\" >/dev/null 2>&1", "zsh", binary],
            timeout: 3, drainWait: 0, killAfter: 0.1)
        return !result.timedOut && result.status == 0
    }
}

extension RightKitHelperProcess {
    /// Runs a tool in `currentDirectory` to the end, terminating it after `timeout`, discarding its
    /// standard error. Blocking.
    public static func capture(
        executable: URL, arguments: [String], environment: [String: String], currentDirectory: URL,
        timeout: TimeInterval, onStart: (Int32) -> Void = { _ in }, onEnd: (Int32) -> Void = { _ in }
    ) throws -> (status: Int32, output: Data) {
        let process = Process()
        process.executableURL = executable
        process.arguments = arguments
        process.currentDirectoryURL = currentDirectory
        process.environment = environment
        process.standardInput = FileHandle.nullDevice
        let output = Pipe()
        process.standardOutput = output
        process.standardError = FileHandle.nullDevice

        try process.run()
        let pid = process.processIdentifier
        onStart(pid)
        defer { onEnd(pid) }

        let watchdog = DispatchWorkItem {
            if process.isRunning { process.terminate() }
        }
        DispatchQueue.global(qos: .utility).asyncAfter(deadline: .now() + timeout, execute: watchdog)
        defer { watchdog.cancel() }

        let data = output.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        return (process.terminationStatus, data)
    }
}
#endif
