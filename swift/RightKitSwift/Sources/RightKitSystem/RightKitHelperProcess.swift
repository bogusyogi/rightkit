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
