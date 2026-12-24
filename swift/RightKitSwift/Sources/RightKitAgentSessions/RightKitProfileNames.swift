import Foundation

/// Names of the form `<base>` for the default profile and `<base>-<slug>` for the others, used for folders and ids.
public enum RightKitProfileNames {
    /// The part after `<base>-`; nil for the default profile and for a name of something else.
    public static func slug(from name: String, base: String) -> String? {
        let prefix = base + "-"
        guard name.hasPrefix(prefix) else { return nil }
        let slug = String(name.dropFirst(prefix.count))
        return slug.isEmpty ? nil : slug
    }

    public static func matches(_ name: String, base: String) -> Bool {
        name == base || name.hasPrefix(base + "-")
    }

    public static func name(base: String, slug: String?) -> String { slug.map { "\(base)-\($0)" } ?? base }

    /// Whether `url` is a folder that holds one of `markers`.
    static func isProfileDirectory(_ url: URL, markers: [String], fileManager: FileManager) -> Bool {
        var isDirectory: ObjCBool = false
        guard fileManager.fileExists(atPath: url.path, isDirectory: &isDirectory),
              isDirectory.boolValue else { return false }
        return markers.contains {
            fileManager.fileExists(atPath: url.appendingPathComponent($0).path)
        }
    }

    /// `path` as one word of a shell command.
    static func shellQuoted(_ path: String) -> String {
        "'" + path.replacingOccurrences(of: "'", with: "'\"'\"'") + "'"
    }
}
