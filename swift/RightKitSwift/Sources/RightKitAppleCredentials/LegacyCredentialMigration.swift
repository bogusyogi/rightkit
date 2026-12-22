import Foundation

public extension SyncedCredentialReconciler {
    /// Moves one pre-RightKit Keychain value into `account`, once: nothing is written when
    /// `existing` (the current item in either scope) already holds text, or when `legacy` has none.
    /// The legacy item is left in place; a failed write is dropped and the next launch retries it.
    func migrateLegacyValue(into account: String, existing: () -> Data?, legacy: () -> Data?) {
        if let data = existing(), String(data: data, encoding: .utf8) != nil { return }
        guard let data = legacy(), let value = String(data: data, encoding: .utf8) else { return }
        _ = store.write(value, account: account, scope: isSyncEnabled ? .synced : .device)
    }
}

#if canImport(Security)
public extension SyncedCredentialReconciler {
    /// ``migrateLegacyValue(into:existing:legacy:)`` over the Keychain. `accessGroup` is the shared
    /// group the current item lives in; the legacy item is searched without one.
    func migrateLegacyItem(service legacyService: String, account legacyAccount: String, into account: String) {
        migrateLegacyValue(
            into: account,
            existing: {
                let current = SecurityAppleCredentialBackend(accessGroup: store.accessGroup)
                return try? current.legacyReadAnyScope(service: store.service, account: account).get()
            },
            legacy: {
                try? SecurityAppleCredentialBackend().legacyReadAnyScope(service: legacyService, account: legacyAccount).get()
            }
        )
    }
}
#endif
