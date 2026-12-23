import Foundation

public extension SyncedCredentialReconciler {
    /// Moves one pre-RightKit Keychain value into `account`, once: nothing is written when
    /// `existing` (the current item in either scope) is there, or when `legacy` holds no text.
    /// The legacy item is left in place, unless sync is on, nothing is current and `account` is
    /// recorded as deleted: then `deleteLegacy` removes it and nothing is copied. False when a read,
    /// the write or that removal failed: nothing was replaced and the caller must try again later.
    @discardableResult
    func migrateLegacyValue(
        into account: String,
        existing: () -> Result<Data?, AppleCredentialError>,
        legacy: () -> Result<Data?, AppleCredentialError>,
        deleteLegacy: () -> Result<Void, AppleCredentialError>
    ) -> Bool {
        guard case let .success(current) = existing() else { return false }
        guard current == nil else { return true }
        if isSyncEnabled {
            switch deletionRecords.readData(account, scope: .synced, broadSynced: true) {
            case .success(nil): break
            case .success:
                guard case .success = deleteLegacy() else { return false }
                return true
            case .failure: return false
            }
        }
        guard case let .success(old) = legacy() else { return false }
        guard let old, let value = String(data: old, encoding: .utf8) else { return true }
        guard case .success = store.write(value, account: account, scope: isSyncEnabled ? .synced : .device)
        else { return false }
        return true
    }
}

#if canImport(Security)
public extension SyncedCredentialReconciler {
    /// ``migrateLegacyValue(into:existing:legacy:deleteLegacy:)`` over the Keychain. `accessGroup` is the shared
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
            },
            deleteLegacy: {
                SecurityAppleCredentialBackend().deleteEverywhere(service: legacyService, account: legacyAccount)
            }
        )
    }
}
#endif
