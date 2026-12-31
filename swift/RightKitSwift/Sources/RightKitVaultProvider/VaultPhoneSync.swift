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

/// Why the last pass did not reach the end, when it was the connection or the sign-in.
public enum VaultPhoneSyncBlocker: String, Equatable, Sendable {
    case offline
    case serverUnavailable = "server_unavailable"
    case signInNeeded = "sign_in_needed"
}

/// What a sign-out could not remove.
public enum VaultSignOutStep: String, Equatable, Sendable, CaseIterable {
    /// The device's sync keys in the Keychain.
    case deviceKeys
    /// The vault copy or the key stored for it.
    case vaultCopy
    /// The vault file, its sync state or queued signals.
    case vaultFiles
    /// The account's names among the AutoFill suggestions.
    case autoFillNames
}

public enum VaultSignOutError: Error, Equatable, Sendable {
    /// The sign-out ran and these are left. `forget()` again removes what is left.
    case incomplete([VaultSignOutStep])
    /// Not everything here is known to be on the server, so nothing was removed.
    case notSent
}

@available(iOS 17.0, macOS 14.0, *)
@MainActor
@Observable
public final class VaultPhoneSync {
    public private(set) var state: VaultPhoneSyncState = .never
    /// nil after a pass that reached the end, and for every other problem.
    public private(set) var blockedBy: VaultPhoneSyncBlocker?
    /// Changes not on the server, as the last pass saw them; nil before one and once sync halted. Later edits are not counted.
    public private(set) var waitingToUpload: Int?
    /// The last pass that synced, kept while later ones fail and across app restarts.
    public private(set) var lastSyncedAt: Date?
    /// A revocation left the root key to be replaced at the next password unlock on the device that made it.
    public private(set) var rootRotationOwed = false
    /// True from the start of a sign-out until all of it is done, across app restarts. Show it before anything
    /// `session.phase` draws, with a way to call `forget()` again. Nothing is removed until that is called.
    public private(set) var signOutUnfinished = false
    /// What the last sign-out left; nil after a restart, when only `signOutUnfinished` is known.
    public private(set) var signOutError: VaultSignOutError?

    @ObservationIgnored private let library: any PhoneVaultLibrary
    @ObservationIgnored private let vaultURL: URL?
    @ObservationIgnored private let session: VaultSessionLockController
    @ObservationIgnored private let deviceKeys: any VaultDeviceKeyPersistence
    @ObservationIgnored private let defaults: UserDefaults
    /// The App Group's store, for the AutoFill extension's own sync.
    @ObservationIgnored private let shared: UserDefaults?
    /// Something was written while a pass ran: another follows it.
    @ObservationIgnored private var again = false
    /// The pass in flight. A sign-out waits for it.
    @ObservationIgnored private var running: Task<PassOutcome, Never>?
    /// What the live line said last, and the wait in flight. A new `listen()` takes over the wait of one that ended.
    @ObservationIgnored private var liveMark: String?
    @ObservationIgnored private var waiting: Task<LiveAnswer, Never>?
    /// Moves at every sign-out: a pass started before one touches nothing after it.
    @ObservationIgnored private var signOuts: UInt64 = 0
    @ObservationIgnored private var pendingRecovery: VaultPendingRecoveryCodes?

    private static let accountKey = "rightkit.vault.phone.account"
    private static let originKey = "rightkit.vault.phone.origin"
    /// The account whose recovery is over while its old codes could not be removed from the device state yet.
    private static let recoveredKey = "rightkit.vault.phone.recovered"
    private static let signingOutKey = "rightkit.vault.phone.signingOut"
    private static let lastSyncedKey = "rightkit.vault.phone.lastSynced"

    public init(library: any PhoneVaultLibrary, vaultURL: URL?, session: VaultSessionLockController,
                deviceKeys: any VaultDeviceKeyPersistence, defaults: UserDefaults = .standard,
                shared: UserDefaults? = nil) {
        self.shared = shared
        self.library = library
        self.vaultURL = vaultURL
        self.session = session
        self.deviceKeys = deviceKeys
        self.defaults = defaults
        self.lastSyncedAt = defaults.object(forKey: Self.lastSyncedKey) as? Date
        // An address whose vault file is gone is a sign-out that stopped part way, also one of an earlier version.
        let stranded = defaults.string(forKey: Self.accountKey) != nil
            && vaultURL.map { !FileManager.default.fileExists(atPath: $0.path) } == true
        self.signOutUnfinished = defaults.bool(forKey: Self.signingOutKey) || stranded
        session.onVaultWritten = { [weak self] in self?.sendWritten() }
        session.registerOnLock { [library] in library.dropPreparedPhoneSync() }
    }

    public var isSetUp: Bool { defaults.string(forKey: Self.accountKey) != nil }

    private var stateURL: URL? { vaultURL?.appendingPathExtension("sync") }

    /// Keeps what getting in produced: the device's seeds, the account's address and the root key. The vault files
    /// are already written. When `pendingRecovery` is set, stores the codes in Keychain-backed device state until
    /// `sync()` completes recovery key takeover (`recovered: true`). When this fails, all of it is taken back,
    /// the installed vault files included, so the person can start again. A phone that is set up is left as it is; one
    /// whose sign-out did not finish, and whose new vault is installed, takes the new account.
    public func adopt(account: String, origin: String, signSeed: Data, encSeed: Data, rootKey: Data,
                      pendingRecovery: VaultPendingRecoveryCodes? = nil) async throws {
        guard !isSetUp || signOutUnfinished else { throw ProviderError.failed("this device already has a vault") }
        // A new vault is installed only where no vault file is: what an unfinished sign-out left is nobody's.
        if signOutUnfinished {
            // The address is what names the old keys: it stays until they are gone.
            if let old = defaults.string(forKey: Self.accountKey), old != account {
                do {
                    try deviceKeys.clearDeviceState(account: old)
                } catch {
                    try? wipeFiles()
                    let failure = VaultSignOutError.incomplete([.deviceKeys])
                    signOutError = failure
                    throw failure
                }
            }
            forgetAddress()
            finishSignOut()
        }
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
        guard running == nil else { return }
        repeat {
            again = false
            _ = await startPass(manual: manual)
        } while again && running == nil
    }

    /// What was just written goes out at once.
    private func sendWritten() {
        guard running == nil else { return again = true }
        Task { await sync() }
    }

    /// Signs in and downloads while the person is still being verified, so that the pass after the unlock only has to
    /// open what came. It costs nothing when it fails. A lock drops it, so call it after `session.didBecomeActive()`.
    public func prepare() {
        guard !signOutUnfinished, running == nil, let request = earlyRequest() else { return }
        let library = self.library
        Task.detached(priority: .userInitiated) { try? request.use(library.preparePhoneSync) }
    }

    private func keepSigningSeed(of device: VaultPersistedDeviceState) {
        guard (try? deviceKeys.loadSigningSeed(account: device.account)) != device.signSeed else { return }
        try? deviceKeys.saveSigningSeed(account: device.account, signSeed: device.signSeed)
    }

    private func earlyRequest() -> VaultOneUseRequest? {
        guard let vaultURL, let account = defaults.string(forKey: Self.accountKey),
              let origin = defaults.string(forKey: Self.originKey) else { return nil }
        return VaultEarlyRequest.make(vaultURL: vaultURL, account: account, origin: origin, deviceKeys: deviceKeys)
    }

    /// Runs a pass whenever another device changed something, until the task is cancelled, the vault locks or the server
    /// turns out not to tell. Call it while the app is in front and the vault is open.
    public func listen() async {
        var failures = 0
        while !Task.isCancelled, session.isUnlocked, !signOutUnfinished {
            let asked = Date()
            guard let wait = waiting ?? startWaiting() else { return }
            let answer = await wait.value
            guard !Task.isCancelled else { return }
            var pause = 0.0
            switch answer {
            case .unserved:
                return
            case .failed:
                failures += 1
                pause = Self.pause(after: failures)
            case .mark(let mark):
                if mark != liveMark {
                    let started = signOuts
                    while let current = running { _ = await current.value }
                    await sync()
                    guard signOuts == started else { return }
                    // Only a pass that got through has seen the change: after another, the old mark asks again.
                    if case .synced = state {
                        liveMark = mark
                        failures = 0
                        // A server that says so without end does not get a pass without end.
                        pause = 0.15
                    } else {
                        failures += 1
                        pause = Self.pause(after: failures)
                    }
                } else if Date().timeIntervalSince(asked) < 5 {
                    pause = 10
                }
            }
            if pause > 0 { try? await Task.sleep(for: .seconds(pause)) }
        }
    }

    private static func pause(after failures: Int) -> Double { failures == 1 ? 1 : failures < 5 ? 10 : 60 }

    private enum LiveAnswer: Sendable {
        case mark(String), unserved, failed
    }

    private struct LiveReply: Decodable {
        let mark: String?
        let unserved: Bool?
    }

    private func startWaiting() -> Task<LiveAnswer, Never>? {
        // The vault is open, so the whole state may be read for a device that has no seed apart yet.
        if session.isUnlocked, let account = defaults.string(forKey: Self.accountKey),
           (try? deviceKeys.loadSigningSeed(account: account)) == nil,
           let device = try? deviceKeys.loadDeviceState(account: account) { keepSigningSeed(of: device) }
        guard let request = earlyRequest() else { return nil }
        let library = self.library
        let mark = liveMark
        let started = signOuts
        let task = Task { () -> LiveAnswer in
            defer { if signOuts == started { waiting = nil } }
            // It blocks for as long as nothing changes, so it gets a thread that no other task waits for.
            return await withCheckedContinuation { done in
                DispatchQueue.global(qos: .utility).async {
                    // The request, with the signing seed in it, is gone before the wait.
                    let wait = try? request.use { try library.phoneChange(requestJSON: $0, mark: mark) }
                    let reply = try? wait?()
                    let said = reply.flatMap { try? JSONDecoder().decode(LiveReply.self, from: $0) }
                    done.resume(returning: said?.unserved == true ? .unserved : said?.mark.map(LiveAnswer.mark) ?? .failed)
                }
            }
        }
        waiting = task
        return task
    }

    private static func request(vaultURL: URL, stateURL: URL, account: String, origin: String, manual: Bool,
                                device: VaultPersistedDeviceState) -> [String: Any] {
        var fields: [String: Any] = [
            "vault_path": vaultURL.path,
            "state_path": stateURL.path,
            "account": account,
            "origin": origin,
            "manual": manual,
            "sign_seed_b64": device.signSeed.base64EncodedString(),
        ]
        if !device.encSeed.isEmpty { fields["enc_seed_b64"] = device.encSeed.base64EncodedString() }
        return fields
    }

    /// The vault keeps the encryption seed now, sealed under the root key: the Keychain need not. When this fails, the
    /// next pass gives it to the vault again.
    private func dropEncryptionSeed(account: String) {
        guard let device = try? deviceKeys.loadDeviceState(account: account), !device.encSeed.isEmpty else { return }
        try? deviceKeys.saveDeviceState(VaultPersistedDeviceState(
            account: device.account, deviceID: device.deviceID, rootDevice: device.rootDevice,
            signSeed: device.signSeed, encSeed: Data(), syncSnapshotJSON: device.syncSnapshotJSON))
    }

    /// A pass, then the sign-out, only when the server has everything written here. The last look and the removal of
    /// the vault are one step in Rust, so nothing AutoFill writes meanwhile is lost. Otherwise throws `.notSent` and
    /// removes nothing; `forget()` is then the person's choice to sign out and lose what was not sent. Returns normally
    /// too when the pass found this device removed from the account, which signs out by itself.
    public func sendThenForget() async throws {
        while let current = running { _ = await current.value }
        if signOutUnfinished { throw signOutError ?? VaultSignOutError.incomplete([]) }
        guard isSetUp else { return }
        switch await startPass(manual: true) {
        case .removed(let failure):
            if let failure { throw failure }
        case .notSent:
            throw VaultSignOutError.notSent
        case .sent:
            try await wipeSentFiles()
            try await forget()
        }
    }

    private enum PassOutcome {
        /// The server has everything this device wrote, as far as the pass saw.
        case sent
        case notSent
        /// The signed device list removed this device; `failure` is what its sign-out could not remove.
        case removed(failure: VaultSignOutError?)
    }

    private func startPass(manual: Bool) async -> PassOutcome {
        let task = Task { () -> PassOutcome in
            defer { running = nil }
            return await pass(manual: manual)
        }
        running = task
        return await task.value
    }

    private func pass(manual: Bool) async -> PassOutcome {
        guard !signOutUnfinished, session.isUnlocked, let vaultURL, let stateURL,
              let account = defaults.string(forKey: Self.accountKey),
              let origin = defaults.string(forKey: Self.originKey) else { return .notSent }
        let started = signOuts
        // After every wait: no sign-out began, so this is still the account the pass is for.
        var current: Bool { signOuts == started }
        state = .syncing
        do {
            guard let device = try deviceKeys.loadDeviceState(account: account) else {
                throw ProviderError.needsApp(.notEnrolled)
            }
            // Also for a device set up before the seed was kept apart.
            keepSigningSeed(of: device)
            // Codes of a finished recovery are never sent again: the server no longer knows the old one.
            let finished = defaults.string(forKey: Self.recoveredKey) == account
            if finished { forgetRecoveryCodes(account: account) }
            let recovery = finished ? nil : pendingRecovery ?? Self.decodePending(device.syncSnapshotJSON)
            var fields = Self.request(vaultURL: vaultURL, stateURL: stateURL, account: account, origin: origin,
                                      manual: manual, device: device)
            if let shared { VaultSyncAddress(account: account, origin: origin).write(shared) }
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
            guard current else { return .notSent }
            let status = try JSONDecoder().decode(Status.self, from: reply)
            excludeFromBackup()
            if status.revoked {
                // Not `forget()`: that waits for this very pass.
                do {
                    try await remove(account: account, revoked: true)
                    return .removed(failure: nil)
                } catch {
                    state = .problem("Could not sync.")
                    return .removed(failure: error as? VaultSignOutError)
                }
            }
            if status.recovered == true {
                pendingRecovery = nil
                defaults.set(account, forKey: Self.recoveredKey)
                forgetRecoveryCodes(account: account)
            }
            if status.encSeedKept == true { dropEncryptionSeed(account: account) }
            rootRotationOwed = status.rootRotationOwed ?? false
            // Another device rotated the root key: the old one no longer opens this vault.
            if let text = status.rootKey, var key = Data(base64Encoded: text) {
                defer { key.resetBytes(in: 0..<key.count) }
                try await session.adoptRotatedRootKey(key)
                guard current else { return .notSent }
            }
            blockedBy = status.blockedBy.flatMap(VaultPhoneSyncBlocker.init(rawValue:))
            waitingToUpload = status.waitingToUpload
            if status.code == "ok" {
                let now = Date()
                lastSyncedAt = now
                defaults.set(now, forKey: Self.lastSyncedKey)
                state = .synced(at: now)
            } else {
                state = .problem(status.problem ?? status.message)
            }
            await session.notifyVaultMutated(written: false)
            // A `problem` is a step that did not happen, such as AutoFill's writes not being read: not all sent.
            let allSent = current && status.code == "ok" && status.problem == nil && status.pendingOps == 0
                && (status.deferredExports ?? 0) == 0 && (status.divergedExports ?? 0) == 0
                && (recovery == nil || status.recovered == true)
            return allSent ? .sent : .notSent
        } catch {
            if current {
                state = .problem("Could not sync.")
                blockedBy = nil
                // It may have sent some of them.
                waitingToUpload = nil
            }
            return .notSent
        }
    }

    /// Removes the codes of a finished recovery. A Keychain that refuses is asked again at the next pass.
    private func forgetRecoveryCodes(account: String) {
        guard (try? deviceKeys.updateSyncSnapshot(account: account, snapshotJSON: "")) != nil else { return }
        defaults.removeObject(forKey: Self.recoveredKey)
    }

    /// Removes this device's vault, keys and address (sign-out, or a removal the signed device list proves), after a
    /// pass in flight has ended. Every step runs even when another fails; what is left is thrown as
    /// `VaultSignOutError.incomplete` and another call takes it up, also after a restart. It does not look for unsent
    /// changes: `sendThenForget()` does.
    public func forget(account: String? = nil, revoked: Bool = false) async throws {
        beginSignOut()
        _ = await running?.value
        try await remove(account: account, revoked: revoked)
    }

    private func beginSignOut() {
        signOuts &+= 1
        liveMark = nil
        waiting = nil
        library.dropPreparedPhoneSync()
        if let shared { VaultSyncAddress.remove(shared) }
        // Written first: an app that ends part way through still knows.
        defaults.set(true, forKey: Self.signingOutKey)
        signOutUnfinished = true
    }

    private func remove(account: String?, revoked: Bool) async throws {
        let account = account ?? defaults.string(forKey: Self.accountKey)
        beginSignOut()
        var left: [VaultSignOutStep] = []
        if let account {
            do { try deviceKeys.clearDeviceState(account: account) } catch {
                left.append(.deviceKeys)
                // The address is what names these keys: kept, or written, until they are gone.
                defaults.set(account, forKey: Self.accountKey)
            }
        }
        do {
            try await session.signOut(revoked: revoked)
            if await session.autoFillNamesRemain() { left.append(.autoFillNames) }
        } catch {
            left.append(.vaultCopy)
        }
        do { try wipeFiles() } catch { left.append(.vaultFiles) }
        // Names left in AutoFill need no address to be cleared, and do not stand in the way of a new set-up.
        if left.allSatisfy({ $0 == .autoFillNames }) { forgetAddress() }
        guard left.isEmpty else {
            let failure = VaultSignOutError.incomplete(left)
            signOutError = failure
            throw failure
        }
        finishSignOut()
    }

    private func finishSignOut() {
        defaults.removeObject(forKey: Self.signingOutKey)
        signOutUnfinished = false
        signOutError = nil
    }

    /// Undoes a set-up that failed part-way. It is a sign-out: what could not be removed is left to finish.
    private func takeBack(account: String) async {
        try? await remove(account: account, revoked: false)
    }

    /// Rust removes the files; after a proven revocation it already has.
    private func wipeFiles() throws {
        guard let vaultURL, let stateURL else { return }
        guard try wipe(["op": "wipe", "vault_path": vaultURL.path, "state_path": stateURL.path]) == "wiped" else {
            throw ProviderError.failed("the vault files could not all be removed")
        }
    }

    /// Removes the vault files only if the server has all they hold; Rust looks and removes under one write lock.
    private func wipeSentFiles() async throws {
        guard let vaultURL, let stateURL, let account = defaults.string(forKey: Self.accountKey),
              let device = try? deviceKeys.loadDeviceState(account: account) else { throw VaultSignOutError.notSent }
        var fields: [String: Any] = [
            "op": "wipe_sent",
            "vault_path": vaultURL.path,
            "state_path": stateURL.path,
            "sign_seed_b64": device.signSeed.base64EncodedString(),
        ]
        if device.encSeed.isEmpty {
            // The vault keeps it. One that locked meanwhile cannot say what it holds, so nothing is removed.
            fields["root_key_b64"] = try? await session.withActiveRootKey(countsAsActivity: false) { $0.base64EncodedString() }
        } else {
            fields["enc_seed_b64"] = device.encSeed.base64EncodedString()
        }
        let screen = try? wipe(fields)
        // The vault goes first: while it is there, nothing was removed. Once it is gone the sign-out goes on.
        if screen != "wiped", FileManager.default.fileExists(atPath: vaultURL.path) {
            throw VaultSignOutError.notSent
        }
    }

    /// A refusal is an answer too (`refused`), not an error of the call.
    private func wipe(_ fields: [String: Any]) throws -> String {
        var request = try Self.json(fields)
        defer { request.resetBytes(in: 0..<request.count) }
        let reply = try library.phoneAccount(requestJSON: request)
        return try JSONDecoder().decode(WipeReply.self, from: reply).screen
    }

    private func forgetAddress() {
        defaults.removeObject(forKey: Self.accountKey)
        defaults.removeObject(forKey: Self.originKey)
        defaults.removeObject(forKey: Self.recoveredKey)
        pendingRecovery = nil
        defaults.removeObject(forKey: Self.lastSyncedKey)
        lastSyncedAt = nil
        blockedBy = nil
        waitingToUpload = nil
        state = .never
    }

    private struct WipeReply: Decodable { let screen: String }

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
        let encSeedKept: Bool?
        let rootKey: String?
        let pendingOps: Int?
        let deferredExports: Int?
        let divergedExports: Int?
        let blockedBy: String?
        let waitingToUpload: Int?

        enum CodingKeys: String, CodingKey {
            case code, message, problem, revoked, recovered
            case rootRotationOwed = "root_rotation_owed"
            case encSeedKept = "enc_seed_kept"
            case rootKey = "root_key_b64"
            case pendingOps = "pending_ops"
            case deferredExports = "deferred_exports"
            case divergedExports = "diverged_exports"
            case blockedBy = "blocked_by"
            case waitingToUpload = "waiting_to_upload"
        }
    }

    private static func json(_ object: [String: Any]) throws -> Data {
        try JSONSerialization.data(withJSONObject: object)
    }
}
#endif
