#if os(macOS)
import Foundation

/// A Codex home folder and the files the app reads in it.
public struct RightKitCodexProfile: Equatable, Hashable, Sendable {
    private static let directoryPrefix = ".codex"
    private static let markers = ["auth.json", "config.toml", "sessions", "history.jsonl", "state_5.sqlite",
                                  "sqlite/codex-dev.db"]

    /// The suffix of an extra profile's directory; nil for the default one.
    public let slug: String?
    public let configDirectory: URL

    public init(slug: String?, configDirectory: URL) {
        self.slug = slug
        self.configDirectory = configDirectory
    }

    public static func `default`(home: URL) -> RightKitCodexProfile {
        RightKitCodexProfile(slug: nil, configDirectory: home.appendingPathComponent(directoryPrefix))
    }

    public static func discover(home: URL,
                                fileManager: FileManager = .default) -> [RightKitCodexProfile] {
        let names = (try? fileManager.contentsOfDirectory(atPath: home.path)) ?? []
        let extras = names.compactMap { name -> RightKitCodexProfile? in
            guard let slug = RightKitProfileNames.slug(from: name, base: directoryPrefix) else { return nil }
            let directory = home.appendingPathComponent(name)
            guard RightKitProfileNames.isProfileDirectory(directory, markers: markers, fileManager: fileManager) else { return nil }
            return RightKitCodexProfile(slug: slug, configDirectory: directory)
        }
        return [.default(home: home)] + extras.sorted { $0.slug! < $1.slug! }
    }

    /// The profiles whose usage is read: only the default one.
    public static func reportingUsage(_ profiles: [RightKitCodexProfile]) -> [RightKitCodexProfile] {
        profiles.filter { $0.slug == nil }
    }

    public var authURL: URL { configDirectory.appendingPathComponent("auth.json") }
    public var stateURL: URL { configDirectory.appendingPathComponent("state_5.sqlite") }
    public var desktopStoreURL: URL { configDirectory.appendingPathComponent("sqlite/codex-dev.db") }

    /// The shell command that signs this profile in.
    public var signInCommand: String {
        guard slug != nil else { return "codex login" }
        let path = RightKitProfileNames.shellQuoted(configDirectory.path)
        return "CODEX_HOME=\(path) codex -c 'cli_auth_credentials_store=\"file\"' login"
    }
}
#endif
