#if os(macOS)
import Foundation

public enum RightKitRegionCapture {
    /// Lets the user drag out a region with the system capture tool and writes it to `file`. False when
    /// the tool fails or nothing was written (the user cancelled). Blocks until the user is done, so
    /// call it off the main thread.
    public static func interactive(to file: URL) -> Bool {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/usr/sbin/screencapture")
        process.arguments = ["-i", "-x", file.path]
        do {
            try process.run()
            process.waitUntilExit()
        } catch {
            return false
        }
        return process.terminationStatus == 0 && FileManager.default.fileExists(atPath: file.path)
    }
}
#endif
