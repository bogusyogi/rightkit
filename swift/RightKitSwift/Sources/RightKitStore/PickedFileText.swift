import Foundation

public enum PickedFileText {
    /// Reads a file the user picked, holding its security scope. Bytes that are not UTF-8 read as empty.
    public static func read(_ url: URL) throws -> String {
        let needsScope = url.startAccessingSecurityScopedResource()
        defer {
            if needsScope { url.stopAccessingSecurityScopedResource() }
        }
        let data = try Data(contentsOf: url)
        return String(data: data, encoding: .utf8) ?? ""
    }

    /// ``read(_:)`` off the caller's actor, so a large file does not block the screen.
    public static func readDetached(_ url: URL) async -> Result<String, Error> {
        await Task.detached(priority: .userInitiated) { try read(url) }.result
    }
}

public enum ElapsedClock {
    /// `mm:ss`, truncating; minutes keep counting past an hour.
    public static func minutesSeconds(_ seconds: TimeInterval) -> String {
        let total = Int(seconds.rounded(.down))
        return String(format: "%02d:%02d", total / 60, total % 60)
    }
}
