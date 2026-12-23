import Foundation

public extension SyncedCredentialReconciler {
    /// Moves one pre-RightKit Keychain value into `account`, once: nothing is written when
    /// `existing` (the current item in either scope) already holds text, or when `legacy` has none.
    /// The legacy item is left in place. False when a read or the write failed: nothing was replaced
    /// and the caller must try again later.
    @discardableResult
    func migrateLegacyValue(
        into account: String,
        existing: () -> Result<Data?, AppleCredentialError>,
        legacy: () -> Result<Data?, AppleCredentialError>
    ) -> Bool {
        guard case let .success(current) = existing() else { return false }
        if let current, String(data: current, encoding: .utf8) != nil { return true }
        guard case let .success(old) = legacy() else { return false }
        guard let old, let value = String(data: old, encoding: .utf8) else { return true }
        guard case .success = store.write(value, account: account, scope: isSyncEnabled ? .synced : .device)
        else { return false }
        return true
    }
}

#if canImport(Security)
public extension SyncedCredentialReconciler {
    /// ``migrateLegacyValue(into:existing:legacy:)`` over the Keychain. `accessGroup` is the shared
    /// group the current item lives in; the legacy item is searched without one.
    @discardableResult
    func migrateLegacyItem(service legacyService: String, account legacyAccount: String, into account: String) -> Bool {
        migrateLegacyValue(
            into: account,
            existing: {
                let current = SecurityAppleCredentialBackend(accessGroup: store.accessGroup)
                return current.legacyReadAnyScope(service: store.service, account: account)
            },
            legacy: {
                SecurityAppleCredentialBackend().legacyReadAnyScope(service: legacyService, account: legacyAccount)
            }
        )
    }
}
#endif
