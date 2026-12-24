#if os(macOS)
import Foundation

public enum RightKitAccountHome {
    public static func path(profilesFolder: String) -> String {
        let env = ProcessInfo.processInfo.environment["HOME"] ?? ""
        guard let entry = getpwuid(getuid()), let dir = entry.pointee.pw_dir else {
            return env.isEmpty ? NSHomeDirectory() : env
        }
        let account = String(cString: dir)
        if env.isEmpty || env.hasPrefix(account + "/" + profilesFolder + "/") || env == account + "/" + profilesFolder {
            return account
        }
        return env
    }

    /// `path` with the home folder written as `~`.
    public static func abbreviated(_ path: String, home: String) -> String {
        guard path.hasPrefix(home + "/") else { return path }
        return "~" + path.dropFirst(home.count)
    }

    public static func childEnvironment(_ inherited: [String: String] = ProcessInfo.processInfo.environment,
                                        profilesFolder: String,
                                        removing: [String]) -> [String: String] {
        var environment = inherited
        environment["HOME"] = path(profilesFolder: profilesFolder)
        for key in removing { environment.removeValue(forKey: key) }
        return environment
    }
}
#endif
