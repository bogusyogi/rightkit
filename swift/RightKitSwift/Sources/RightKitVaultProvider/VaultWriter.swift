import Foundation

// The host app's writes to the vault copy: save a login and create a passkey. The app is the one writer of the vault, so
// these run in the app, or in the iOS extension for a save. A write takes the root key the app's open session holds, or
// reads the stored one after a fresh verification of the person, and the C ABI opens and closes the vault inside the call. None of these methods holds an open vault handle.

/// An origin the platform itself vouched for: a passkey request names the page it came from, or a privileged browser reports
/// it. The host app must not build one from text the person typed, or a login could be saved for a site the person never saw.
public struct PlatformVerifiedOrigin: Equatable, Sendable {
    /// `https://host` or `https://host:port`, lower-case.
    public let origin: String

    /// nil when `reported` is not an https origin with a host.
    public init?(platformReported reported: String) {
        guard let origin = ServiceOrigin.normalize(reported) else { return nil }
        self.origin = origin
    }
}

/// A login to save. The password is a Swift String: it cannot be wiped here, so the caller keeps no copy after the save.
public struct NewLogin: Equatable, Sendable {
    public let origin: PlatformVerifiedOrigin
    public let title: String
    public let username: String
    public let password: String

    public init(origin: PlatformVerifiedOrigin, title: String, username: String, password: String) {
        self.origin = origin
        self.title = title
        self.username = username
        self.password = password
    }
}

public struct VaultWriter<Library: VaultCopyLibrary>: Sendable {
    private let library: Library
    private let vaultURL: URL
    private let rootKeys: RootKeyStore
    let reasons: VaultCopyReasons
    /// Told the key that was released for a write, before the write.
    private let released: @Sendable (Data) -> Void

    public init(library: Library, vaultURL: URL, rootKeys: RootKeyStore,
                reasons: VaultCopyReasons = VaultCopyReasons(),
                released: @escaping @Sendable (Data) -> Void = { _ in }) {
        self.released = released
        self.library = library
        self.vaultURL = vaultURL
        self.rootKeys = rootKeys
        self.reasons = reasons
    }

    /// Saves a new login for the platform-verified origin, never over an existing one, and returns its record id.
    public func saveLogin(_ login: NewLogin) async throws -> String {
        try await saveLogin(login) { try await releaseKey(reason: reasons.saveLogin) }
    }

    /// The same, with the key of a session that is already open.
    public func saveLogin(_ login: NewLogin, rootKey: Data) async throws -> String {
        try await saveLogin(login) { rootKey.withUnsafeBytes { Data($0) } }
    }

    private func saveLogin(_ login: NewLogin, key release: () async throws -> Data) async throws -> String {
        try library.checkABI()
        try VaultCopyAnswer.refuseNUL(login.title, login.username, login.password)
        let target = try Self.encode(SaveTarget(webOrigin: login.origin.origin, originFrameworkVerified: true))
        var key = try await release()
        defer { key.resetBytes(in: 0..<key.count) }
        try Task.checkCancellation()
        return try VaultCopyAnswer.decode(SavedAnswer.self) {
            try library.saveLogin(path: vaultURL.path, key: key, targetJSON: target, title: login.title,
                                  username: login.username, password: login.password)
        }.id
    }

    /// Saves a new login, unless exactly one login of the origin has this user name: then nothing is written and that
    /// login is named, for the person to choose. One verification of the person covers the look and the save.
    public func saveLoginOrOfferUpdate(_ login: NewLogin) async throws -> PasswordSaveOutcome {
        try library.checkABI()
        try VaultCopyAnswer.refuseNUL(login.title, login.username, login.password)
        let target = try Self.encode(SaveTarget(webOrigin: login.origin.origin, originFrameworkVerified: true))
        var key = try await releaseKey(reason: reasons.saveLogin)
        defer { key.resetBytes(in: 0..<key.count) }
        do {
            let answer = try VaultCopyAnswer.decode(UpdateAnswer.self) {
                try library.loginUpdateCandidate(path: vaultURL.path, key: key, targetJSON: target,
                                                 username: login.username)
            }
            if let found = answer.match { return .canUpdate(found) }
        } catch ProviderError.unavailable {
            // This library cannot look for one: a new login, as before.
        }
        return .saved(try await saveLogin(login, rootKey: key))
    }

    /// Replaces the password of the login the person chose to update; the old one stays in the item's history.
    public func updateLogin(_ login: NewLogin, replacing candidate: PasswordUpdateCandidate) async throws -> String {
        try library.checkABI()
        try VaultCopyAnswer.refuseNUL(candidate.recordID, login.username, login.password)
        let target = try Self.encode(SaveTarget(webOrigin: login.origin.origin, originFrameworkVerified: true))
        var key = try await releaseKey(reason: reasons.saveLogin)
        defer { key.resetBytes(in: 0..<key.count) }
        try Task.checkCancellation()
        return try VaultCopyAnswer.decode(SavedAnswer.self) {
            try library.updateLogin(path: vaultURL.path, key: key, targetJSON: target, recordID: candidate.recordID,
                                    revision: candidate.revision, username: login.username, password: login.password)
        }.id
    }

    /// Creates a passkey in the vault and returns the registration the system needs. `verifiedOrigin` is the page the
    /// request came from, as the platform reported it. The person is verified by the root-key read before the create.
    public func createPasskey(_ request: PasskeyRegistrationRequest,
                              verifiedOrigin: PlatformVerifiedOrigin) async throws -> PasskeyRegistration {
        try await createPasskey(request, verifiedOrigin: verifiedOrigin) {
            try await releaseKey(reason: reasons.createPasskey(request.rpID))
        }
    }

    /// The same, with the key of a session that is already open. The caller has verified the person for this creation.
    public func createPasskey(_ request: PasskeyRegistrationRequest, verifiedOrigin: PlatformVerifiedOrigin,
                              rootKey: Data) async throws -> PasskeyRegistration {
        try await createPasskey(request, verifiedOrigin: verifiedOrigin) { rootKey.withUnsafeBytes { Data($0) } }
    }

    private func createPasskey(_ request: PasskeyRegistrationRequest, verifiedOrigin: PlatformVerifiedOrigin,
                               key release: () async throws -> Data) async throws -> PasskeyRegistration {
        try library.checkABI()
        guard !request.rpID.isEmpty, request.clientDataHash.count == 32,
              request.supportedAlgorithms.isEmpty || request.supportedAlgorithms.contains(-7)
        else { throw ProviderError.refused("malformed passkey request") }
        try VaultCopyAnswer.refuseNUL(request.rpID, request.userName)
        // The system's client data hash is what the credential signs over; the privileged-origin path takes it as given.
        let caller = try Self.encode(PrivilegedCaller(privilegedOrigin: verifiedOrigin.origin,
                                                      clientDataHash: Base64URL.encode(request.clientDataHash)))
        // The privileged path does not build client data, so the challenge is not signed over. It is random anyway.
        let challenge = Data((0..<32).map { _ in UInt8.random(in: UInt8.min...UInt8.max) })
        let creation = try Self.encode(CreationOptions(request: request, challenge: Base64URL.encode(challenge)))
        var key = try await release()
        defer { key.resetBytes(in: 0..<key.count) }
        try Task.checkCancellation()
        let created = try VaultCopyAnswer.decode(CreatedAnswer.self) {
            try library.createPasskey(path: vaultURL.path, key: key, callerJSON: caller, creationJSON: creation,
                                      userVerified: true)
        }
        guard let response = try? JSONDecoder().decode(RegistrationResponse.self, from: Data(created.response_json.utf8)),
              let credentialID = Base64URL.decode(response.id),
              let attestation = Base64URL.decode(response.response.attestationObject)
        else { throw VaultCopyAnswer.refused }
        return PasskeyRegistration(credentialID: credentialID, attestationObject: attestation)
    }

    /// A fresh verification of the person, then the root key. The caller zeroes the copy it gets.
    private func releaseKey(reason: String) async throws -> Data {
        guard FileManager.default.fileExists(atPath: vaultURL.path) else {
            throw ProviderError.needsApp(.notEnrolled)
        }
        guard rootKeys.isStored(for: vaultURL) else { throw MasterPasswordLimit.keyNotStored(vaultURL) }
        // A request that was ended asks for nothing.
        try Task.checkCancellation()
        let key = try await rootKeys.read(reason: reason)
        released(key)
        return key
    }

    private static func encode<T: Encodable>(_ value: T) throws -> String {
        guard let data = try? JSONEncoder().encode(value), let text = String(data: data, encoding: .utf8) else {
            throw ProviderError.failed("request is not JSON")
        }
        return text
    }
}

// The JSON the ABI reads. Field names follow the Rust side (rightkit-vault-provider), not Swift style.

// The answers are at file scope because Swift refuses a type declared inside a generic context.
private struct SavedAnswer: Decodable { let id: String }

private struct UpdateAnswer: Decodable { let match: PasswordUpdateCandidate? }

private struct CreatedAnswer: Decodable { let response_json: String }

private struct SaveTarget: Encodable {
    let webOrigin: String
    /// The platform's claim that the origin is verified. Only a `PlatformVerifiedOrigin` may reach here.
    let originFrameworkVerified: Bool

    enum CodingKeys: String, CodingKey {
        case webOrigin = "web_origin"
        case originFrameworkVerified = "origin_framework_verified"
    }
}

private struct PrivilegedCaller: Encodable {
    let privilegedOrigin: String
    let clientDataHash: String

    enum CodingKeys: String, CodingKey {
        case privilegedOrigin = "privileged_origin"
        case clientDataHash = "client_data_hash"
    }
}

/// The WebAuthn creation options the core reads (`PublicKeyCredentialCreationOptions`, the members it uses).
private struct CreationOptions: Encodable {
    struct RelyingParty: Encodable {
        let id: String
        let name: String
    }

    struct User: Encodable {
        let id: String
        let name: String
        let displayName: String
    }

    struct Parameter: Encodable {
        let type: String
        let alg: Int
    }

    struct Excluded: Encodable {
        let type: String
        let id: String
    }

    let challenge: String
    let excludeCredentials: [Excluded]
    let rp: RelyingParty
    let user: User
    let pubKeyCredParams: [Parameter]

    init(request: PasskeyRegistrationRequest, challenge: String) {
        self.challenge = challenge
        self.excludeCredentials = request.excludedCredentialIDs.map {
            Excluded(type: "public-key", id: Base64URL.encode($0))
        }
        self.rp = RelyingParty(id: request.rpID, name: request.rpID)
        self.user = User(id: Base64URL.encode(request.userHandle), name: request.userName,
                         displayName: request.userName)
        // ES256 is the one algorithm the core makes.
        self.pubKeyCredParams = [Parameter(type: "public-key", alg: -7)]
    }
}

/// The registration response, as far as the system needs it: the credential id and the attestation object.
private struct RegistrationResponse: Decodable {
    struct Attestation: Decodable {
        let attestationObject: String
    }

    let id: String
    let response: Attestation
}
