import Foundation

// The vault-copy path: open the sealed vault file with the root key through the host's C ABI. It works cold, with no engine.
// Every call opens the vault, does one thing and closes it: nothing stays resident in an extension that has a small memory
// limit, and no key outlives the request that verified the person. With no stored key, the typed master password opens the
// vault for one request (`session(password:)`).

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
    public var oneTimeCode: String

    public init(fillPassword: String = "Verify to fill a password",
                chooseLogin: String = "Verify to choose a login",
                saveLogin: String = "Verify to save a login",
                signIn: @escaping @Sendable (_ relyingParty: String) -> String = { "Verify to sign in with a passkey for \($0)" },
                createPasskey: @escaping @Sendable (_ relyingParty: String) -> String = { "Verify to create a passkey for \($0)" },
                chooseFillItem: String = "Verify to choose a card or address",
                fillCard: String = "Verify to fill a card",
                fillAddress: String = "Verify to fill an address",
                oneTimeCode: String = "Verify to fill a one-time code") {
        self.fillPassword = fillPassword
        self.chooseLogin = chooseLogin
        self.saveLogin = saveLogin
        self.signIn = signIn
        self.createPasskey = createPasskey
        self.chooseFillItem = chooseFillItem
        self.fillCard = fillCard
        self.fillAddress = fillAddress
        self.oneTimeCode = oneTimeCode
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

public struct VaultCopyBackend<Library: VaultCopyLibrary>: MasterPasswordBackend {
    public let library: Library
    private let vaultURL: URL
    private let rootKeys: RootKeyStore
    private let indexURL: URL?
    private let chooserKeys: ChooserKeySessionStore?
    let reasons: VaultCopyReasons
    /// True only where the vault file is this device's own vault (iOS). Where an engine owns the vault and this file is a
    /// copy of it (macOS), a write here would be lost, so it is refused.
    private let writes: Bool
    /// Keeps the key of a request for the sync that goes with it.
    private let sync: VaultAutoFillSync?

    public init(library: Library, vaultURL: URL, rootKeys: RootKeyStore,
                reasons: VaultCopyReasons = VaultCopyReasons(),
                indexURL: URL? = nil,
                chooserKeys: ChooserKeySessionStore? = nil,
                writes: Bool = false, sync: VaultAutoFillSync? = nil) {
        self.writes = writes
        self.sync = sync
        self.library = library
        self.vaultURL = vaultURL
        self.rootKeys = rootKeys
        self.reasons = reasons
        self.indexURL = indexURL
        self.chooserKeys = chooserKeys
    }

    public func session(password: String) throws -> MasterPasswordSession {
        try library.checkABI()
        guard FileManager.default.fileExists(atPath: vaultURL.path) else { throw ProviderError.needsApp(.notEnrolled) }
        guard MasterPasswordLimit.fits(vaultURL) else { throw ProviderError.needsApp(.passwordNeedsApp) }
        guard let enrol = library as? any VaultCopyEnrolLibrary else { throw ProviderError.needsApp(.deviceUnlockOff) }
        // A C string would be cut at a NUL: such a password is simply wrong.
        guard !password.utf8.contains(0) else { throw ProviderError.needsApp(.vaultKeyMismatch) }
        var key = try enrol.enrol(path: vaultURL.path, password: password)
        defer { key.resetBytes(in: 0..<key.count) }
        guard key.count == 32 else { throw ProviderError.failed("the unwrapped key has the wrong length") }
        let held = RequestKey(key)
        let backend = VaultCopyBackend(library: library, vaultURL: vaultURL, rootKeys: held, reasons: reasons,
                                       writes: writes, sync: sync)
        return MasterPasswordSession(backend: backend, end: { held.wipe() })
    }

    /// The biometric key read verifies the user for this request. No key outlives it.
    private func withVerifiedKey<T>(reason: String, _ body: (Data) throws -> T) async throws -> T {
        try library.checkABI()
        guard FileManager.default.fileExists(atPath: vaultURL.path) else {
            throw ProviderError.needsApp(.notEnrolled)
        }
        guard rootKeys.isStored(for: vaultURL) else { throw MasterPasswordLimit.keyNotStored(vaultURL) }
        // A request that was ended asks for nothing, and does nothing with an approval that comes late.
        try Task.checkCancellation()
        var key = try await rootKeys.read(reason: reason)
        defer { key.resetBytes(in: 0..<key.count) }
        // After the wait, and directly before what may write.
        try Task.checkCancellation()
        sync?.hold(key)
        return try body(key)
    }

    /// Releases both the vault root key and the independently provisioned chooser index key within a single
    /// freshly verified biometric session, zeroing both copies before returning.
    private func withVerifiedChooserKeys<T>(reason: String, chooserKeys: ChooserKeySessionStore, indexURL: URL,
                                            _ body: (Data, Data) throws -> T) async throws -> T {
        try library.checkABI()
        guard FileManager.default.fileExists(atPath: vaultURL.path) else {
            throw ProviderError.needsApp(.notEnrolled)
        }
        guard chooserKeys.isStored(for: vaultURL) else { throw MasterPasswordLimit.keyNotStored(vaultURL) }
        guard FileManager.default.fileExists(atPath: indexURL.path),
              chooserKeys.indexKeyExists() else {
            throw ProviderError.needsApp(.notEnrolled)
        }
        // A request that was ended asks for nothing, and does nothing with an approval that comes late.
        try Task.checkCancellation()
        var pair = try await chooserKeys.readVaultAndIndexKeys(reason: reason)
        defer {
            pair.vaultKey.resetBytes(in: 0..<pair.vaultKey.count)
            pair.indexKey.resetBytes(in: 0..<pair.indexKey.count)
        }
        try Task.checkCancellation()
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
        guard writes else { throw ProviderError.needsApp(.registrationOnThisPath) }
        // The system has already matched the calling site or app to the relying party before it asks a provider.
        guard let origin = PlatformVerifiedOrigin(platformReported: "https://\(request.rpID)") else {
            throw ProviderError.refused("the relying party is not a site")
        }
        guard let phone = library as? any PhoneVaultLibrary else {
            return try await writer.createPasskey(request, verifiedOrigin: origin)
        }
        // The request the vault core reads; it builds the WebAuthn options itself.
        let asked = RegistrationAsked(
            rp_id: request.rpID, client_data_hash: Base64URL.encode(request.clientDataHash),
            user_name: request.userName, user_handle: Base64URL.encode(request.userHandle),
            algorithms: request.supportedAlgorithms, excluded: request.excludedCredentialIDs.map(Base64URL.encode))
        let json = String(decoding: try JSONEncoder().encode(asked), as: UTF8.self)
        return try await withVerifiedKey(reason: reasons.createPasskey(request.rpID)) { key in
            let answer = try VaultCopyAnswer.decode(RegisteredAnswer.self) {
                try phone.registerPasskey(path: vaultURL.path, key: key, requestJSON: json, userVerified: true)
            }
            guard let id = Base64URL.decode(answer.credential_id),
                  let attestation = Base64URL.decode(answer.attestation_object)
            else { throw VaultCopyAnswer.refused }
            return PasskeyRegistration(credentialID: id, attestationObject: attestation)
        }
    }

    public func savePassword(_ request: PasswordSaveRequest) async throws -> String {
        try await writer.saveLogin(try newLogin(request))
    }

    public func savePasswordOrOfferUpdate(_ request: PasswordSaveRequest) async throws -> PasswordSaveOutcome {
        try await writer.saveLoginOrOfferUpdate(try newLogin(request))
    }

    public func updatePassword(_ request: PasswordSaveRequest,
                               replacing candidate: PasswordUpdateCandidate) async throws -> String {
        try await writer.updateLogin(try newLogin(request), replacing: candidate)
    }

    private func newLogin(_ request: PasswordSaveRequest) throws -> NewLogin {
        guard writes else { throw ProviderError.needsApp(.registrationOnThisPath) }
        guard let origin = PlatformVerifiedOrigin(platformReported: request.serviceURL) else {
            throw ProviderError.refused("only an https site can be saved")
        }
        // An empty title takes the site's name in the vault core.
        return NewLogin(origin: origin, title: request.title, username: request.user, password: request.password)
    }

    private var writer: VaultWriter<Library> {
        let sync = sync
        return VaultWriter(library: library, vaultURL: vaultURL, rootKeys: rootKeys, reasons: reasons,
                           released: { sync?.hold($0) })
    }

    public func loginEntries(forServiceURLs serviceURLs: [String], codesOnly: Bool) async throws -> [LoginEntry] {
        guard let phone = library as? any PhoneVaultLibrary else { throw ProviderError.unavailable }
        let data = try JSONEncoder().encode(EntriesRequest(services: serviceURLs, codes_only: codesOnly))
        let request = String(decoding: data, as: UTF8.self)
        return try await withVerifiedKey(reason: reasons.chooseLogin) { key in
            try Self.entries(phone, path: vaultURL.path, key: key, requestJSON: request)
        }
    }

    private static func entries<L: PhoneVaultLibrary>(_ library: L, path: String, key: Data,
                                                      requestJSON: String) throws -> [LoginEntry] {
        let vault = try library.open(path: path, key: key)
        defer { library.close(vault) }
        return try VaultCopyAnswer.decode(EntriesAnswer.self) {
            try library.loginEntries(vault, requestJSON: requestJSON)
        }.entries
    }

    public func oneTimeCode(recordID: String, serviceURL: String) async throws -> String {
        guard let phone = library as? any PhoneVaultLibrary else { throw ProviderError.unavailable }
        try VaultCopyAnswer.refuseNUL(recordID, serviceURL)
        return try await withVerifiedKey(reason: reasons.oneTimeCode) { key in
            try Self.code(phone, path: vaultURL.path, key: key, recordID: recordID, serviceURL: serviceURL)
        }
    }

    private static func code<L: PhoneVaultLibrary>(_ library: L, path: String, key: Data, recordID: String,
                                                   serviceURL: String) throws -> String {
        let vault = try library.open(path: path, key: key)
        defer { library.close(vault) }
        return try VaultCopyAnswer.decode(CodeAnswer.self) {
            try library.oneTimeCode(vault, recordID: recordID, serviceURL: serviceURL)
        }.code
    }

    public func signInChoices(forServiceURLs serviceURLs: [String], rpID: String,
                              allowed: [Data]) async throws -> VaultSignInChoices {
        try await withVault(reason: reasons.chooseLogin) { vault in
            var json = try library.identities(vault)
            defer { json.resetBytes(in: 0..<json.count) }
            return try VaultIdentities.decode(json).choices(forServiceURLs: serviceURLs, rpID: rpID, allowed: allowed)
        }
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
        return try await withVault(reason: reasons.chooseLogin) { vault in
            var json = try library.identities(vault)
            defer { json.resetBytes(in: 0..<json.count) }
            return try VaultIdentities.decode(json).choices(forServiceURLs: wanted).passwords
        }
    }
}

// The answers are at file scope because Swift refuses a type declared inside a generic context.
private struct EntriesRequest: Encodable { let services: [String]; let codes_only: Bool }

private struct EntriesAnswer: Decodable { let entries: [LoginEntry] }

private struct RegistrationAsked: Encodable {
    let rp_id: String
    let client_data_hash: String
    let user_name: String
    let user_handle: String
    let algorithms: [Int]
    let excluded: [String]
}

private struct RegisteredAnswer: Decodable { let credential_id: String; let attestation_object: String }

private struct CodeAnswer: Decodable { let code: String }

private struct PasswordAnswer: Decodable { let user: String; let password: String }

private struct AssertionAnswer: Decodable {
    let credential_id: String
    let authenticator_data: String
    let signature: String
    let user_handle: String
}
