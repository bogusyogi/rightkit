#if os(macOS)
import Foundation

/// The alert sounds of a Mac: the user's own, this Mac's and the system's.
public struct RightKitSystemSounds: Sendable {
    private static let extensions = ["aiff", "aif", "m4a", "wav", "caf"]

    private let directories: [String]

    public init(home: URL) {
        directories = [
            home.appendingPathComponent("Library/Sounds").path, "/Library/Sounds", "/System/Library/Sounds",
        ]
    }

    /// Each name once, sorted.
    public var names: [String] {
        var seen = Set<String>()
        var names: [String] = []
        for directory in directories {
            let files = (try? FileManager.default.contentsOfDirectory(atPath: directory)) ?? []
            for file in files.sorted() {
                let url = URL(fileURLWithPath: file)
                guard Self.extensions.contains(url.pathExtension.lowercased()) else { continue }
                let name = url.deletingPathExtension().lastPathComponent
                if seen.insert(name).inserted { names.append(name) }
            }
        }
        return names.sorted { $0.localizedCaseInsensitiveCompare($1) == .orderedAscending }
    }

    /// The first match, in the user's own folder before the shared ones.
    public func url(for name: String) -> URL? {
        for directory in directories {
            for ext in Self.extensions {
                let url = URL(fileURLWithPath: directory).appendingPathComponent("\(name).\(ext)")
                if FileManager.default.fileExists(atPath: url.path) { return url }
            }
        }
        return nil
    }
}
#endif
