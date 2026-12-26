#if os(macOS)
import Foundation

/// Why a privileged helper must not move a path. The host words each case.
public enum RightKitTrashRefusal: Equatable, Sendable {
    case notAbsolute
    case unsafeComponents
    case systemLocation
    case notInsideApplications
    case outsideAllowedLocations
    case appleItem
    case missing
    case notCanonical
    case symbolicLink
    case appleAppWithoutReceipt
    case containsHelper
}

/// What a root helper may move to a user's Trash: an item inside `/Applications`, or inside one of the
/// allowed `/Library` folders, that is canonical, not a link, not Apple's and not the helper itself.
public struct RightKitTrashPolicy: Sendable {
    public static let defaultLibraryFolders: Set<String> = [
        "Application Support", "Caches", "Preferences", "LaunchAgents", "LaunchDaemons",
        "PrivilegedHelperTools", "Logs", "Internet Plug-Ins", "PreferencePanes", "Audio",
    ]

    static let denied = [
        "/system", "/usr", "/bin", "/sbin", "/private", "/library/apple", "/applications/utilities",
    ]

    public let libraryFolders: Set<String>

    public init(libraryFolders: Set<String> = RightKitTrashPolicy.defaultLibraryFolders) {
        self.libraryFolders = libraryFolders
    }

    public func refusal(for path: String) -> RightKitTrashRefusal? {
        guard path.hasPrefix("/"), !path.contains("\0") else { return .notAbsolute }
        let parts = path.split(separator: "/", omittingEmptySubsequences: false).dropFirst().map(String.init)
        if parts.isEmpty || parts.contains(where: { $0.isEmpty || $0 == "." || $0 == ".." }) {
            return .unsafeComponents
        }
        let lower = path.lowercased()
        for prefix in Self.denied where lower == prefix || lower.hasPrefix(prefix + "/") {
            return .systemLocation
        }
        if parts[0] == "Applications" {
            guard parts.count >= 2 else { return .notInsideApplications }
        } else if parts[0] == "Library" {
            guard parts.count >= 3, libraryFolders.contains(parts[1]) else {
                return .outsideAllowedLocations
            }
            let name = parts[2].lowercased()
            if name == "apple" || name.hasPrefix("com.apple.") { return .appleItem }
        } else {
            return .outsideAllowedLocations
        }
        var resolved = [CChar](repeating: 0, count: Int(PATH_MAX))
        guard realpath(path, &resolved) != nil else { return .missing }
        guard String(cString: resolved) == path else { return .notCanonical }
        var info = stat()
        guard lstat(path, &info) == 0 else { return .missing }
        if (info.st_mode & 0o170000) == 0o120000 { return .symbolicLink }
        if parts[0] == "Applications", Self.isAppleProtected(top: "/Applications/" + parts[1]) {
            return .appleAppWithoutReceipt
        }
        if let own = Bundle.main.executablePath,
           let real = realpath(own, nil) {
            defer { free(real) }
            if Self.takesAway(String(cString: real), moving: path) { return .containsHelper }
        }
        return nil
    }

    /// Whether moving `path` takes away `executable`: it is that file, or a folder above it.
    static func takesAway(_ executable: String, moving path: String) -> Bool {
        executable == path || executable.hasPrefix(path + "/")
    }

    private static func isAppleProtected(top: String) -> Bool {
        var bundles = [top]
        if !top.hasSuffix(".app") {
            let kids = (try? FileManager.default.contentsOfDirectory(atPath: top)) ?? []
            bundles = kids.filter { $0.hasSuffix(".app") }.map { top + "/" + $0 }
        }
        for bundle in bundles {
            let plist = bundle + "/Contents/Info.plist"
            guard let data = FileManager.default.contents(atPath: plist),
                  let info = try? PropertyListSerialization.propertyList(from: data, format: nil) as? [String: Any],
                  let id = info["CFBundleIdentifier"] as? String else { continue }
            if id.lowercased().hasPrefix("com.apple."),
               !FileManager.default.fileExists(atPath: bundle + "/Contents/_MASReceipt/receipt") {
                return true
            }
        }
        return false
    }
}
#endif
