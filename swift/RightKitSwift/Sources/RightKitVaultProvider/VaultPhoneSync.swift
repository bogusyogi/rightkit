#if canImport(Observation) && canImport(AuthenticationServices) && !os(watchOS)
import Foundation
import Observation

// The phone's vault: installed once from what pairing or recovery produced, then synced. Every rule is in Rust
// (`rightkit-vault-provider`, module `phone`); this holds the account's address, hands the keys across and reports.

public struct VaultPendingRecoveryCodes: Codable, Equatable, Sendable {
    public let oldCode: String
    public let newCode: String

    public init(oldCode: String, newCode: String) {
        self.oldCode = oldCode
        self.newCode = newCode
    }

    enum CodingKeys: String, CodingKey {
        case oldCode = "old_code"
        case newCode = "new_code"
    }
}

public enum VaultPhoneSyncState: Equatable, Sendable {
    case never
    case syncing
    case synced(at: Date)
    /// The pass ran and the server or the state refused something; the words are Rust's.
    case problem(String)
}

@available(iOS 17.0, macOS 14.0, *)
@MainActor
@Observable
public final class VaultPhoneSync {
    public private(set) var state: VaultPhoneSyncState = .never
    /// A revocation left the root key to be replaced at the next password unlock on the device that made it.
    public private(set) var rootRotationOwed = false

    @ObservationIgnored private let library: any PhoneVaultLibrary
    @ObservationIgnored private let vaultURL: URL?
    @ObservationIgnored private let session: VaultSessionLockController
    @ObservationIgnored private let deviceKeys: any VaultDeviceKeyPersistence
    @ObservationIgnored private let defaults: UserDefaults
    @ObservationIgnored private var running = false
    @ObservationIgnored private var pendingRecovery: VaultPendingRecoveryCodes?

    private static let accountKey = "rightkit.vault.phone.account"
    private static let originKey = "rightkit.vault.phone.origin"
    /// The account whose recovery is over while its old codes could not be removed from the device state yet.
    private static let recoveredKey = "rightkit.vault.phone.recovered"

    public init(library: any PhoneVaultLibrary, vaultURL: URL?, session: VaultSessionLockController,
                deviceKeys: any VaultDeviceKeyPersistence, defaults: UserDefaults = .standard) {
        self.library = library
        self.vaultURL = vaultURL
        self.session = session
        self.deviceKeys = deviceKeys
        self.defaults = defaults
    }

    public var isSetUp: Bool { defaults.string(forKey: Self.accountKey) != nil }

    private var stateURL: URL? { vaultURL?.appendingPathExtension("sync") }

    /// Keeps what getting in produced: the device's seeds, the account's address and the root key. The vault files
    /// are already written. When `pendingRecovery` is set, stores the codes in Keychain-backed device state until
    /// `sync()` completes recovery key takeover (`recovered: true`). When this fails, all of it is taken back,
    /// the installed vault files included, so the person can start again. A phone that is set up is left as it is.
    public func adopt(account: String, origin: String, signSeed: Data, encSeed: Data, rootKey: Data,
                      pendingRecovery: VaultPendingRecoveryCodes? = nil) async throws {
        guard !isSetUp else { throw ProviderError.failed("this device already has a vault") }
        session.discardStoredKeys()
        do {
            let pendingJSON = try pendingRecovery.map { try Self.encodePending($0) } ?? ""
            try deviceKeys.saveDeviceState(VaultPersistedDeviceState(
                account: account, deviceID: "", rootDevice: "", signSeed: signSeed, encSeed: encSeed,
                syncSnapshotJSON: pendingJSON))
            self.pendingRecovery = pendingRecovery
            excludeFromBackup()
            defaults.removeObject(forKey: Self.recoveredKey)
            defaults.set(account, forKey: Self.accountKey)
            defaults.set(origin, forKey: Self.originKey)
            try await session.adoptInstalledVault(rootKey: rootKey)
        } catch {
            await takeBack(account: account)
            throw error
        }
    }

    /// One pass, when the vault is unlocked. Applies what websites signalled first, so it goes out with the pass.
    public func sync(manual: Bool = false) async {
        guard !running, session.isUnlocked, let vaultURL, let stateURL,
              let account = defaults.string(forKey: Self.accountKey),
              let origin = defaults.string(forKey: Self.originKey) else { return }
        running = true
        defer { running = false }
        state = .syncing
        do {
            guard let device = try deviceKeys.loadDeviceState(account: account) else {
                throw ProviderError.needsApp(.notEnrolled)
            }
            // Codes of a finished recovery are never sent again: the server no longer knows the old one.
            let finished = defaults.string(forKey: Self.recoveredKey) == account
            if finished { forgetRecoveryCodes(account: account) }
            let recovery = finished ? nil : pendingRecovery ?? Self.decodePending(device.syncSnapshotJSON)
            var fields: [String: Any] = [
                "vault_path": vaultURL.path,
                "state_path": stateURL.path,
                "account": account,
                "origin": origin,
                "manual": manual,
                "sign_seed_b64": device.signSeed.base64EncodedString(),
                "enc_seed_b64": device.encSeed.base64EncodedString(),
            ]
            if let recovery {
                fields["recovery"] = [
                    "old_code": recovery.oldCode,
                    "new_code": recovery.newCode,
                ]
            }
            var request = try Self.json(fields)
            defer { request.resetBytes(in: 0..<request.count) }
            let sent = request
            let library = self.library
            var reply = try await session.withActiveRootKey(countsAsActivity: false) { key in
                let owned = key.withUnsafeBytes { Data($0) }
                return try await Task.detached {
                    var mine = owned
                    defer { mine.resetBytes(in: 0..<mine.count) }
                    // A signal that cannot be applied waits in its queue; it must not stop the pass.
                    _ = try? library.applySignals(vaultPath: vaultURL.path, key: mine)
                    return try library.syncPhoneVault(requestJSON: sent, key: mine)
                }.value
            }
            defer { reply.resetBytes(in: 0..<reply.count) }
            let status = try JSONDecoder().decode(Status.self, from: reply)
            excludeFromBackup()
            if status.revoked {
                try await forget(account: account, revoked: true)
                return
            }
            if status.recovered == true {
                pendingRecovery = nil
                defaults.set(account, forKey: Self.recoveredKey)
                forgetRecoveryCodes(account: account)
            }
            rootRotationOwed = status.rootRotationOwed ?? false
            // Another device rotated the root key: the old one no longer opens this vault.
            if let text = status.rootKey, var key = Data(base64Encoded: text) {
                defer { key.resetBytes(in: 0..<key.count) }
                try await session.adoptInstalledVault(rootKey: key)
            }
            state = status.code == "ok"
                ? .synced(at: Date())
                : .problem(status.problem ?? status.message)
            await session.notifyVaultMutated()
        } catch {
            state = .problem("Could not sync.")
        }
    }

    /// Removes the codes of a finished recovery. A Keychain that refuses is asked again at the next pass.
    private func forgetRecoveryCodes(account: String) {
        guard (try? deviceKeys.updateSyncSnapshot(account: account, snapshotJSON: "")) != nil else { return }
        defaults.removeObject(forKey: Self.recoveredKey)
    }

    /// Removes this device's vault, keys and address (sign-out, or a removal the signed device list proves).
    public func forget(account: String? = nil, revoked: Bool = false) async throws {
        let account = account ?? defaults.string(forKey: Self.accountKey)
        if let account { try deviceKeys.clearDeviceState(account: account) }
        try await session.signOut(revoked: revoked)
        try wipeFiles()
        forgetAddress()
    }

    /// Undoes a set-up that failed part-way. Each step runs whether or not another one could.
    private func takeBack(account: String) async {
        try? deviceKeys.clearDeviceState(account: account)
        try? await session.signOut()
        try? wipeFiles()
        forgetAddress()
    }

    /// Rust removes the files; after a proven revocation it already has.
    private func wipeFiles() throws {
        guard let vaultURL, let stateURL else { return }
        let request = try Self.json(["op": "wipe", "vault_path": vaultURL.path, "state_path": stateURL.path])
        _ = try library.phoneAccount(requestJSON: request)
    }

    private func forgetAddress() {
        defaults.removeObject(forKey: Self.accountKey)
        defaults.removeObject(forKey: Self.originKey)
        defaults.removeObject(forKey: Self.recoveredKey)
        pendingRecovery = nil
        state = .never
    }

    private struct PendingWrapper: Codable {
        let pendingRecovery: VaultPendingRecoveryCodes
        enum CodingKeys: String, CodingKey {
            case pendingRecovery = "pending_recovery"
        }
    }

    private static func encodePending(_ codes: VaultPendingRecoveryCodes) throws -> String {
        let data = try JSONEncoder().encode(PendingWrapper(pendingRecovery: codes))
        return String(decoding: data, as: UTF8.self)
    }

    private static func decodePending(_ raw: String) -> VaultPendingRecoveryCodes? {
        guard !raw.isEmpty, let data = raw.data(using: .utf8) else { return nil }
        return try? JSONDecoder().decode(PendingWrapper.self, from: data).pendingRecovery
    }

    /// The vault and the sync state stay on this device. A write replaces the file and with it this mark, so it is set
    /// again after every install and pass.
    private func excludeFromBackup() {
        for url in [vaultURL, stateURL].compactMap({ $0 }) {
            var values = URLResourceValues()
            values.isExcludedFromBackup = true
            var marked = url
            try? marked.setResourceValues(values)
        }
    }

    private struct Status: Decodable {
        let code: String
        let message: String
        let problem: String?
        let revoked: Bool
        let recovered: Bool?
        let rootRotationOwed: Bool?
        let rootKey: String?

        enum CodingKeys: String, CodingKey {
            case code, message, problem, revoked, recovered
            case rootRotationOwed = "root_rotation_owed"
            case rootKey = "root_key_b64"
        }
    }

    private static func json(_ object: [String: Any]) throws -> Data {
        try JSONSerialization.data(withJSONObject: object)
    }
}
#endif
