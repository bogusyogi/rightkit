#if os(macOS)
import Foundation
import RightKitAgentSessions

extension RightKitClaudeProfile {
    /// Whether a keychain item exists under one of the profile's services. The item is found, never read.
    public func hasKeychainCredential(
        exists: (_ services: [String]) -> Bool = { ForeignKeychainItem.newest(services: $0) != nil }
    ) -> Bool {
        exists(keychainServices)
    }

    /// `discover` where a profile has a credential when its keychain item exists.
    public static func discover(
        home: URL, withoutCredential: (RightKitClaudeProfile) -> Void,
        keychainItemExists: (_ services: [String]) -> Bool = { ForeignKeychainItem.newest(services: $0) != nil }
    ) -> [RightKitClaudeProfile] {
        discover(home: home, hasCredential: { $0.hasKeychainCredential(exists: keychainItemExists) },
                 withoutCredential: withoutCredential)
    }

    /// `all` where a profile has a credential when its keychain item exists.
    public static func all(
        home: URL, managedAccounts: URL, withoutCredential: (RightKitClaudeProfile) -> Void,
        keychainItemExists: (_ services: [String]) -> Bool = { ForeignKeychainItem.newest(services: $0) != nil }
    ) -> [RightKitClaudeProfile] {
        all(home: home, managedAccounts: managedAccounts,
            hasCredential: { $0.hasKeychainCredential(exists: keychainItemExists) },
            withoutCredential: withoutCredential)
    }
}
#endif
