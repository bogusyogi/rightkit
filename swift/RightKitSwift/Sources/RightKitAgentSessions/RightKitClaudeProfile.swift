#if os(macOS)
import Foundation
import RightKitSystem

extension String {
    /// The text without surrounding space, or nil when nothing is left.
    package var nonEmptyPlan: String? {
        let trimmed = trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }
}

/// A Claude Code sign-in: its configuration directory, its account file and its keychain item.
public struct RightKitClaudeProfile: Equatable, Hashable, Sendable {
    /// The suffix of an extra profile's directory; nil for the default one.
    public let slug: String?
    public let configDirectory: URL
    /// The host made the directory; the user did not.
    public var isManaged: Bool

    public init(slug: String?, configDirectory: URL, isManaged: Bool = false) {
        self.slug = slug
        self.configDirectory = configDirectory
        self.isManaged = isManaged
    }

    public static func `default`(home: URL) -> RightKitClaudeProfile {
        RightKitClaudeProfile(slug: nil,
                              configDirectory: home.appendingPathComponent(RightKitClaudeProfileFiles.directoryPrefix))
    }

    public static func discover(home: URL,
                                hasCredential: (RightKitClaudeProfile) -> Bool,
                                withoutCredential: (RightKitClaudeProfile) -> Void) -> [RightKitClaudeProfile] {
        let names = (try? FileManager.default.contentsOfDirectory(atPath: home.path)) ?? []
        let extras = names.compactMap { name -> RightKitClaudeProfile? in
            guard let slug = RightKitClaudeProfileFiles.slug(fromDirectoryName: name) else { return nil }
            let directory = home.appendingPathComponent(name)
            guard RightKitClaudeProfileFiles.isProfileDirectory(directory) else { return nil }
            let candidate = RightKitClaudeProfile(slug: slug, configDirectory: directory)
            guard hasCredential(candidate) else {
                withoutCredential(candidate)
                return nil
            }
            return candidate
        }
        return [RightKitClaudeProfile.default(home: home)]
            + extras.sorted { $0.slug! < $1.slug! }
    }

    /// The profiles of `home`, then those in `managedAccounts`, one folder per account. An account that is
    /// already listed is left out.
    public static func all(home: URL, managedAccounts root: URL,
                           hasCredential: (RightKitClaudeProfile) -> Bool,
                           withoutCredential: (RightKitClaudeProfile) -> Void) -> [RightKitClaudeProfile] {
        var profiles = discover(home: home, hasCredential: hasCredential, withoutCredential: withoutCredential)
        let names = (try? FileManager.default.contentsOfDirectory(atPath: root.path)) ?? []
        for name in names.sorted() where !name.hasPrefix(".") {
            let profile = RightKitClaudeProfile(slug: "cli-\(name)",
                                                configDirectory: root.appendingPathComponent(name),
                                                isManaged: true)
            let account = profile.accountID()
            guard RightKitClaudeProfileFiles.isProfileDirectory(profile.configDirectory), hasCredential(profile),
                  !profiles.contains(where: {
                      $0.slug == profile.slug || (account != nil && $0.accountID() == account)
                  })
            else { continue }
            profiles.append(profile)
        }
        return profiles
    }

    /// The profile watched for a switch of accounts: the default one.
    public static func followedForAccountSwitch(_ profiles: [RightKitClaudeProfile]) -> RightKitClaudeProfile? {
        profiles.first { $0.slug == nil }
    }

    /// A name taken from the first part of the mail domain, such as `Example` for `me@example.com`.
    public static func accountLabel(forAddress address: String?) -> String? {
        guard let address, let at = address.lastIndex(of: "@") else { return nil }
        let domain = address[address.index(after: at)...]
        guard let first = domain.split(separator: ".", omittingEmptySubsequences: false)
                  .first.map(String.init),
              !first.isEmpty,
              first.rangeOfCharacter(from: .letters) != nil
        else { return nil }
        return first.prefix(1).uppercased() + first.dropFirst()
    }

    /// `base` with the signed-in account's label, or without one, with the profile's slug in parentheses.
    public func labelledName(_ base: String) -> String {
        if let label = Self.accountLabel(forAddress: signedInAddress()) { return "\(base) \(label)" }
        return slug.map { "\(base) (\($0))" } ?? base
    }

    /// One name per profile id: `name`, or `addressed` with the address when two profiles share a name.
    public static func distinctNames(for profiles: [RightKitClaudeProfile], id: (RightKitClaudeProfile) -> String,
                                     name nameOf: (RightKitClaudeProfile) -> String,
                                     addressed: (_ address: String) -> String) -> [String: String] {
        var sharing: [String: Int] = [:]
        for profile in profiles { sharing[nameOf(profile), default: 0] += 1 }

        var names: [String: String] = [:]
        for profile in profiles {
            let name = nameOf(profile)
            guard sharing[name, default: 0] > 1,
                  let address = profile.signedInAddress()
            else { names[id(profile)] = name; continue }
            names[id(profile)] = addressed(address)
        }
        return names
    }

    public var sessionsDirectory: URL { configDirectory.appendingPathComponent("sessions") }

    public var projectsDirectory: URL { configDirectory.appendingPathComponent("projects") }

    public var accountFileURL: URL {
        RightKitClaudeProfileFiles.accountFile(configDirectory: configDirectory, isDefault: slug == nil)
    }

    private func account() -> RightKitClaudeProfileFiles.Account? {
        RightKitClaudeProfileFiles.account(at: accountFileURL)
    }

    public func signedInAddress() -> String? {
        guard let address = account()?.emailAddress, !address.isEmpty else { return nil }
        return address
    }

    public func organizationID() -> String? {
        guard let uuid = account()?.organizationUuid, !uuid.isEmpty else { return nil }
        return uuid
    }

    public func organizationPlan() -> String? {
        guard let type = account()?.organizationType?.nonEmptyPlan else { return nil }
        let prefix = "claude_"
        return type.hasPrefix(prefix) ? String(type.dropFirst(prefix.count)).nonEmptyPlan : type
    }

    public func accountID() -> String? {
        guard let uuid = account()?.accountUuid, !uuid.isEmpty else { return nil }
        return uuid
    }

    public var keychainServices: [String] {
        let suffixed = "\(RightKitClaudeProfileFiles.keychainService)-\(RightKitClaudeProfileFiles.keychainSuffix(forPath: configDirectory.path))"
        return slug == nil ? [suffixed, RightKitClaudeProfileFiles.keychainService] : [suffixed]
    }

    public var keychainService: String { keychainServices[0] }

    /// The shell command that signs this profile in.
    public var signInCommand: String {
        guard slug != nil else { return "claude" }
        let path = RightKitProfileNames.shellQuoted(configDirectory.path)
        return "CLAUDE_CONFIG_DIR=\(path) claude"
    }
}
#endif
