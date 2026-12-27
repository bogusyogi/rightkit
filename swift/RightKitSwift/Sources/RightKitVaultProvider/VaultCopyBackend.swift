import Foundation

// The vault-copy path: open the sealed vault file with the root key through the host's C ABI. It works cold, with no engine.
// Every call opens the vault, does one thing and closes it: nothing stays resident in an extension that has a small memory
// limit, and no key outlives the request that verified the person.

/// The reasons shown with the person's verification. They default to neutral text; a host replaces them with its own wording.
public struct VaultCopyReasons: Sendable {
    public var fillPassword: String
    public var chooseLogin: String
    public var saveLogin: String
    /// The reason shown when a passkey is used for `relyingParty`.
    public var signIn: @Sendable (_ relyingParty: String) -> String
    /// The reason shown when a passkey is created for `relyingParty`.
    public var createPasskey: @Sendable (_ relyingParty: String) -> String
    public var chooseFillItem: String
    public var fillCard: String
    public var fillAddress: String

    public init(fillPassword: String = "Verify to fill a password",
                chooseLogin: String = "Verify to choose a login",
                saveLogin: String = "Verify to save a login",
                signIn: @escaping @Sendable (_ relyingParty: String) -> String = { "Verify to sign in with a passkey for \($0)" },
                createPasskey: @escaping @Sendable (_ relyingParty: String) -> String = { "Verify to create a passkey for \($0)" },
                chooseFillItem: String = "Verify to choose a card or address",
                fillCard: String = "Verify to fill a card",
                fillAddress: String = "Verify to fill an address") {
        self.fillPassword = fillPassword
        self.chooseLogin = chooseLogin
        self.saveLogin = saveLogin
        self.signIn = signIn
        self.createPasskey = createPasskey
        self.chooseFillItem = chooseFillItem
        self.fillCard = fillCard
        self.fillAddress = fillAddress
    }
}

/// The identities of the vault copy for the host app's sync, given a key the app already holds (it just unlocked the vault).
/// No biometric prompt here: the host chooses when to call it. It cannot sign or fill; only the backend below can.
public struct VaultCopyIdentitySource<Library: VaultCopyLibrary>: IdentitySource {
    private let library: Library
    private let vaultURL: URL
    private let rootKey: @Sendable () async throws -> Data

    public init(library: Library, vaultURL: URL, rootKey: @escaping @Sendable () async throws -> Data) {
        self.library = library
        self.vaultURL = vaultURL
        self.rootKey = rootKey
    }

    public func identities() async throws -> [IdentityRecord] {
        try library.checkABI()
        guard FileManager.default.fileExists(atPath: vaultURL.path) else { throw ProviderError.needsApp(.notEnrolled) }
        var key = try await rootKey()
        defer { key.resetBytes(in: 0..<key.count) }
        let vault = try library.open(path: vaultURL.path, key: key)
        defer { library.close(vault) }
        var json = try library.identities(vault)
        defer { json.resetBytes(in: 0..<json.count) }
        return IdentityRecord.records(from: try VaultIdentities.decode(json))
    }
}

public struct VaultCopyBackend<Library: VaultCopyLibrary>: CredentialBackend {
    public let library: Library
    private let vaultURL: URL
    private let rootKeys: RootKeyStore
    private let indexURL: URL?
    private let chooserKeys: ChooserKeySessionStore?
    let reasons: VaultCopyReasons

    public init(library: Library, vaultURL: URL, rootKeys: RootKeyStore,
                reasons: VaultCopyReasons = VaultCopyReasons(),
                indexURL: URL? = nil,
                chooserKeys: ChooserKeySessionStore? = nil) {
        self.library = library
        self.vaultURL = vaultURL
        self.rootKeys = rootKeys
        self.reasons = reasons
        self.indexURL = indexURL
        self.chooserKeys = chooserKeys
    }

    /// The biometric key read verifies the user for this request. No key outlives it.
    private func withVerifiedKey<T>(reason: String, _ body: (Data) throws -> T) async throws -> T {
        try library.checkABI()
        guard FileManager.default.fileExists(atPath: vaultURL.path), rootKeys.exists() else {
            throw ProviderError.needsApp(.notEnrolled)
        }
        var key = try await rootKeys.read(reason: reason)
        defer { key.resetBytes(in: 0..<key.count) }
        return try body(key)
    }

    /// Releases both the vault root key and the independently provisioned chooser index key within a single
    /// freshly verified biometric session, zeroing both copies before returning.
    private func withVerifiedChooserKeys<T>(reason: String, chooserKeys: ChooserKeySessionStore, indexURL: URL,
                                            _ body: (Data, Data) throws -> T) async throws -> T {
        try library.checkABI()
        guard FileManager.default.fileExists(atPath: vaultURL.path),
              FileManager.default.fileExists(atPath: indexURL.path),
              chooserKeys.exists(),
              chooserKeys.indexKeyExists() else {
            throw ProviderError.needsApp(.notEnrolled)
        }
        var pair = try await chooserKeys.readVaultAndIndexKeys(reason: reason)
        defer {
            pair.vaultKey.resetBytes(in: 0..<pair.vaultKey.count)
            pair.indexKey.resetBytes(in: 0..<pair.indexKey.count)
        }
        return try body(pair.vaultKey, pair.indexKey)
    }

    /// Opens the vault after the person was verified, runs body and closes the handle.
    public func withVault<T>(reason: String, _ body: (Library.Vault) throws -> T) async throws -> T {
        try await withVerifiedKey(reason: reason) { key in
            let vault = try library.open(path: vaultURL.path, key: key)
            defer { library.close(vault) }
            return try body(vault)
        }
    }

    public func fillPassword(_ request: PasswordFillRequest) async throws -> PasswordFill {
        try VaultCopyAnswer.refuseNUL(request.recordID, request.serviceURL, request.expectedUser ?? "")
        return try await withVerifiedKey(reason: reasons.fillPassword) { key in
            let answer = try VaultCopyAnswer.decode(PasswordAnswer.self) {
                try library.selectedPasswordFill(path: vaultURL.path, key: key, recordID: request.recordID,
                                                 serviceURL: request.serviceURL, expectedUser: request.expectedUser)
            }
            return PasswordFill(user: answer.user, password: answer.password)
        }
    }

    public func assertPasskey(_ request: PasskeyAssertRequest) async throws -> PasskeyAssertion {
        try VaultCopyAnswer.refuseNUL(request.rpID)
        return try await withVault(reason: reasons.signIn(request.rpID)) { vault in
            let answer = try VaultCopyAnswer.decode(AssertionAnswer.self) {
                try library.passkeyAssert(vault, rpID: request.rpID, clientDataHash: request.clientDataHash,
                                          credentialID: request.credentialID, userVerified: true)
            }
            guard let id = Base64URL.decode(answer.credential_id),
                  let data = Base64URL.decode(answer.authenticator_data),
                  let signature = Base64URL.decode(answer.signature),
                  let handle = Base64URL.decode(answer.user_handle)
            else { throw VaultCopyAnswer.refused }
            return PasskeyAssertion(credentialID: id, authenticatorData: data, signature: signature, userHandle: handle)
        }
    }

    public func registerPasskey(_ request: PasskeyRegistrationRequest) async throws -> PasskeyRegistration {
        // A new passkey is a write to the vault, and the vault has one writer. On iOS that is the app (it also syncs); a
        // second writer in the extension would lose updates to a stale copy. The app creates it with `VaultWriter`.
        // Handing the request from the extension to the app is not built yet, so the extension says so.
        throw ProviderError.needsApp(.registrationOnThisPath)
    }

    public func passwordCandidates(forServiceURLs serviceURLs: [String]) async throws -> [PasswordIdentityRecord] {
        let wanted = Array(Set(serviceURLs.compactMap(ServiceOrigin.normalize))).sorted()
        guard !wanted.isEmpty else { return [] }
        // When paired with an encrypted chooser index + key, query the bounded index path inside a single
        // verified biometric session and never open a full vault handle. Missing/stale index fails closed.
        if let indexURL, let chooserKeys, let indexed = library as? any IndexedChooserLibrary {
            return try await withVerifiedChooserKeys(reason: reasons.chooseLogin, chooserKeys: chooserKeys, indexURL: indexURL) { vaultKey, indexKey in
                var seen = Set<String>()
                var out: [PasswordIdentityRecord] = []
                for origin in wanted {
                    var json = try indexed.indexedPasswordCandidates(
                        vaultPath: vaultURL.path,
                        indexPath: indexURL.path,
                        vaultKey: vaultKey,
                        indexKey: indexKey,
                        serviceURL: origin
                    )
                    defer { json.resetBytes(in: 0..<json.count) }
                    let listing = try VaultIdentities.decode(json)
                    for candidate in listing.passwords where seen.insert(candidate.recordID).inserted {
                        out.append(candidate)
                    }
                }
                return out
            }
        }
        let wantedSet = Set(wanted)
        return try await withVault(reason: reasons.chooseLogin) { vault in
            var json = try library.identities(vault)
            defer { json.resetBytes(in: 0..<json.count) }
            // Display filter only. The vault compares the exact origin again when the chosen login is filled.
            return try VaultIdentities.decode(json).passwords.filter { login in
                login.origins.contains { wantedSet.contains($0) }
            }
        }
    }
}

// The answers are at file scope because Swift refuses a type declared inside a generic context.
private struct PasswordAnswer: Decodable { let user: String; let password: String }

private struct AssertionAnswer: Decodable {
    let credential_id: String
    let authenticator_data: String
    let signature: String
    let user_handle: String
}
