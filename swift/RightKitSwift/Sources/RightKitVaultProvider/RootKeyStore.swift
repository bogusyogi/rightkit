import Foundation

// The root key of the vault copy. Reading it is the one place a fill's user verification happens on the vault-copy path.

/// How well the stored key is bound to the person's biometry.
public enum RootKeyProtection: Int, Comparable, Sendable {
    /// The item carries `.userPresence` and the store evaluates the device-owner policy first, so Face ID or Touch ID with
    /// the device passcode as the fallback opens it.
    case userPresenceWithBiometricGate = 1
    /// The item is created with `.biometryCurrentSet`: only the enrolled fingers or face open it, and a change of the
    /// enrolled set invalidates it.
    case biometryCurrentSet = 2

    public static func < (lhs: RootKeyProtection, rhs: RootKeyProtection) -> Bool { lhs.rawValue < rhs.rawValue }
}

public protocol RootKeyStore: Sendable {
    var protection: RootKeyProtection { get }
    /// Stores (or replaces) the 32-byte root key.
    func store(_ key: Data) throws
    /// Verifies the person with biometry NOW and returns the key. A fresh context per call: nothing is reused.
    func read(reason: String) async throws -> Data
    /// Whether the item exists, decided without a prompt.
    func exists() -> Bool
    /// Removes the item. Throws when it cannot.
    func remove() throws
}

/// Extends `RootKeyStore` with an independently provisioned 32-byte chooser index key, released in
/// the exact same freshly verified biometric session as the vault root key for bounded AutoFill lookups.
public protocol ChooserKeySessionStore: RootKeyStore {
    /// Stores (or replaces) the 32-byte independently provisioned chooser index key.
    func storeIndexKey(_ key: Data) throws
    /// Verifies the person with biometry once and releases both the 32-byte vault root key and the
    /// 32-byte chooser index key under that single authenticated session.
    func readVaultAndIndexKeys(reason: String) async throws -> (vaultKey: Data, indexKey: Data)
    /// Whether the chooser index key item exists, decided without a prompt.
    func indexKeyExists() -> Bool
    /// Removes the chooser index key item. Throws when it cannot.
    func removeIndexKey() throws
}

extension RootKeyStore {
    /// Removes the chooser index key, where the store has one, then the root key: stopped half way, the index key is never
    /// left beside a switch that reads off. Both are tried; the first failure is thrown.
    func removeKeys() throws {
        var failure: Error?
        if let chooser = self as? ChooserKeySessionStore {
            do { try chooser.removeIndexKey() } catch { failure = error }
        }
        do { try remove() } catch { failure = failure ?? error }
        if let failure { throw failure }
    }

    /// Whether a key that belongs to the vault at `vaultURL` is stored. One marked by `discardKeys` is nobody's.
    func isStored(for vaultURL: URL?) -> Bool {
        exists() && (self is RequestKey || !UnownedKeys.areMarked(vaultURL))
    }

    /// Removes keys that no vault here owns. Where that fails they are marked, so nothing reads or renews them.
    func discardKeys(for vaultURL: URL?) throws {
        do {
            try removeKeys()
            UnownedKeys.mark(false, vaultURL)
        } catch {
            UnownedKeys.mark(true, vaultURL)
            throw error
        }
    }
}

/// An empty file beside the vault, which the app and its extension both see.
enum UnownedKeys {
    private static func url(_ vaultURL: URL) -> URL { vaultURL.appendingPathExtension("nokey") }

    static func areMarked(_ vaultURL: URL?) -> Bool {
        vaultURL.map { FileManager.default.fileExists(atPath: url($0).path) } ?? false
    }

    static func mark(_ unowned: Bool, _ vaultURL: URL?) {
        guard let vaultURL else { return }
        if unowned {
            try? Data().write(to: url(vaultURL))
        } else {
            try? FileManager.default.removeItem(at: url(vaultURL))
        }
    }
}

/// The account a vault file is for. nil where it cannot be read.
enum VaultAccount {
    private struct Header: Decodable { let account: String }

    static func of(_ data: Data) -> String? { (try? JSONDecoder().decode(Header.self, from: data))?.account }

    /// Whether `vaultURL` holds a vault of the same account as `sealedVault`.
    static func isKept(at vaultURL: URL, by sealedVault: Data) -> Bool {
        guard FileManager.default.fileExists(atPath: vaultURL.path),
              let old = try? Data(contentsOf: vaultURL, options: .mappedIfSafe) else { return false }
        return of(old) == of(sealedVault)
    }
}
