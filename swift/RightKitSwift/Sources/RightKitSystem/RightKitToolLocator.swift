#if os(macOS)
import Foundation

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
