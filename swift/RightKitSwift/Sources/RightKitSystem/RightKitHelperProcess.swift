#if os(macOS)
import Foundation

public enum RightKitHelperProcess {
    /// Runs a bundled tool to the end, terminating it after `timeout`. Returns its standard output
    /// when it exits 0 and its standard error otherwise; nil when it could not be started. Blocking.
    public static func run(executable: URL, arguments: [String], environment: [String: String],
                           timeout: TimeInterval) -> (ok: Bool, data: Data)? {
        guard FileManager.default.isExecutableFile(atPath: executable.path) else { return nil }
        let process = Process()
        process.executableURL = executable
        process.arguments = arguments
        process.environment = environment
        let out = Pipe()
        let err = Pipe()
        process.standardOutput = out
        process.standardError = err
        process.standardInput = FileHandle.nullDevice
        do { try process.run() } catch { return nil }
        DispatchQueue.global().asyncAfter(deadline: .now() + timeout) {
            if process.isRunning { process.terminate() }
        }
        final class Sink: @unchecked Sendable { var data = Data() }
        let errorSink = Sink()
        let errorRead = DispatchGroup()
        errorRead.enter()
        DispatchQueue.global().async {
            errorSink.data = err.fileHandleForReading.readDataToEndOfFile()
            errorRead.leave()
        }
        let data = out.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        errorRead.wait()
        return process.terminationStatus == 0 ? (true, data) : (false, errorSink.data)
    }
}
#endif

#if os(macOS)
extension RightKitHelperProcess {
    /// Starts a bundled tool and leaves it running, with no standard streams. False when there is
    /// no such executable; `run()`'s error is thrown.
    @discardableResult
    public static func launchDetached(executable: URL, arguments: [String], environment: [String: String]) throws -> Bool {
        guard FileManager.default.isExecutableFile(atPath: executable.path) else { return false }
        let process = Process()
        process.executableURL = executable
        process.arguments = arguments
        process.environment = environment
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        process.standardInput = FileHandle.nullDevice
        try process.run()
        return true
    }
}
#endif
