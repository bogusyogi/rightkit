import Foundation

// A passkey backend that asks the running engine, the one holder of the vault keys, over its passkey service. The provider
// holds no key and no passkey on this path. The service has no password method, so passwords and the identity listing come
// from the vault copy (`FallbackBackend`).

/// The connection to the engine's passkey service. The concrete transport is `EngineClientTransport` over RightKitSwift's
/// engine client, or any other transport a host supplies.
public protocol PasskeyEngineTransport: Sendable {
    /// One request/response. `params` is a JSON object; the answer is the JSON `result` object. Throws
    /// `EngineTransportFailure` for anything that is not an answer.
    func call(method: String, params: Data) async throws -> Data
}

public enum EngineTransportFailure: Error, Equatable, Sendable {
    /// The engine answered with an error frame carrying this stable code.
    case service(code: String)
    /// Nothing is listening, or the connection closed.
    case unreachable
    /// Something answered that is not the engine executable (the verified connect refused it). Nothing was sent.
    case hostNotVerified
}

/// The engine's method names and the reasons shown with the person's verification. The method names default to the
/// engine's own; the reasons default to neutral text, and a host replaces them with its own wording.
public struct EnginePasskeyConfiguration: Sendable {
    public var statusMethod: String
    public var createMethod: String
    public var getMethod: String
    /// The reason shown when a passkey is used for `relyingParty`.
    public var signInReason: @Sendable (_ relyingParty: String) -> String
    /// The reason shown when a passkey is created for `relyingParty`.
    public var createReason: @Sendable (_ relyingParty: String) -> String

    public init(statusMethod: String = "vault.passkey.status",
                createMethod: String = "vault.passkey.create",
                getMethod: String = "vault.passkey.get",
                signInReason: @escaping @Sendable (_ relyingParty: String) -> String = { "Verify to sign in with a passkey for \($0)" },
                createReason: @escaping @Sendable (_ relyingParty: String) -> String = { "Verify to create a passkey for \($0)" }) {
        self.statusMethod = statusMethod
        self.createMethod = createMethod
        self.getMethod = getMethod
        self.signInReason = signInReason
        self.createReason = createReason
    }
}

public struct EnginePasskeyBackend: CredentialBackend {
    /// The only proof this provider ever sends: the person was verified for this operation.
    static let proofVerification = "verification"

    private let configuration: EnginePasskeyConfiguration
    private let transport: PasskeyEngineTransport
    private let verifier: UserVerifier

    public init(configuration: EnginePasskeyConfiguration = EnginePasskeyConfiguration(),
                transport: PasskeyEngineTransport, verifier: UserVerifier) {
        self.configuration = configuration
        self.transport = transport
        self.verifier = verifier
    }

    /// Whether the engine is running and its vault is unlocked. Any failure is "no".
    public func isUnlocked() async -> Bool {
        guard let answer = try? await transport.call(method: configuration.statusMethod, params: Data("null".utf8)),
              let object = try? JSONSerialization.jsonObject(with: answer) as? [String: Any]
        else { return false }
        return object["unlocked"] as? Bool == true
    }

    public func fillPassword(_ request: PasswordFillRequest) async throws -> PasswordFill {
        // The engine has no password method. A fallback backend serves it.
        throw ProviderError.unavailable
    }

    public func passwordCandidates(forServiceURLs serviceURLs: [String]) async throws -> [PasswordIdentityRecord] {
        throw ProviderError.unavailable
    }

    public func assertPasskey(_ request: PasskeyAssertRequest) async throws -> PasskeyAssertion {
        guard request.clientDataHash.count == 32, !request.credentialID.isEmpty else {
            throw ProviderError.refused("malformed passkey request")
        }
        // Ask whether the engine can answer before the person is prompted: a prompt followed by "engine locked" would be
        // followed by a second prompt on the fallback path.
        guard await isUnlocked() else { throw ProviderError.unavailable }
        // The engine takes the verification as a fact, so the person is verified first and only then asked.
        try Task.checkCancellation()
        try await verifier.verify(reason: configuration.signInReason(request.rpID))
        let params: [String: Any] = [
            "rp_id": request.rpID,
            "client_data_hash": Base64URL.encode(request.clientDataHash),
            "allow": [String](),
            "credential_id": Base64URL.encode(request.credentialID),
            "user_proof": Self.proofVerification,
            "transaction_id": Self.transactionID(),
        ]
        let answer = try await call(configuration.getMethod, params)
        guard let credentialID = Self.binary(answer, "credential_id"),
              let authenticatorData = Self.binary(answer, "authenticator_data"),
              let signature = Self.binary(answer, "signature")
        else { throw ProviderError.refused("the engine's answer is incomplete") }
        // The engine omits the user handle when an allow list is given; this request sends none, so it is present. If it is
        // not, fall back to the identity's own handle, which `VerifiedBackend` then compares with the request's.
        let userHandle = Self.binary(answer, "user_handle") ?? request.expectedUserHandle ?? Data()
        return PasskeyAssertion(credentialID: credentialID, authenticatorData: authenticatorData,
                                signature: signature, userHandle: userHandle)
    }

    public func registerPasskey(_ request: PasskeyRegistrationRequest) async throws -> PasskeyRegistration {
        guard request.supportedAlgorithms.isEmpty || request.supportedAlgorithms.contains(-7) else {
            throw ProviderError.refused("relying party does not accept ES256")
        }
        guard await isUnlocked() else { throw ProviderError.unavailable }
        try Task.checkCancellation()
        try await verifier.verify(reason: configuration.createReason(request.rpID))
        let params: [String: Any] = [
            "rp_id": request.rpID,
            "client_data_hash": Base64URL.encode(request.clientDataHash),
            "user": [
                "id": Base64URL.encode(request.userHandle),
                "name": request.userName,
                "display_name": request.userName,
            ] as [String: Any],
            // The engine refuses an empty list; ES256 is the one algorithm the core supports.
            "algorithms": [-7],
            // The request's exclude list is not sent: the platform does not expose one on iOS 17 and macOS 14. The core still
            // refuses a duplicate it finds in its own vault.
            "exclude": [String](),
            "user_proof": Self.proofVerification,
            "transaction_id": Self.transactionID(),
        ]
        let answer = try await call(configuration.createMethod, params)
        guard let credentialID = Self.binary(answer, "credential_id"),
              let authenticatorData = Self.binary(answer, "authenticator_data")
        else { throw ProviderError.refused("the engine's answer is incomplete") }
        let registration = PasskeyRegistration(
            credentialID: credentialID,
            attestationObject: AttestationObject.none(authenticatorData: authenticatorData)
        )
        try AssertionCheck.verify(registration, authenticatorData: authenticatorData, for: request)
        return registration
    }

    // MARK: Wire

    private func call(_ method: String, _ params: [String: Any]) async throws -> [String: Any] {
        guard JSONSerialization.isValidJSONObject(params),
              let body = try? JSONSerialization.data(withJSONObject: params)
        else { throw ProviderError.failed("request is not JSON") }
        // Directly before the engine is asked, which may write.
        try Task.checkCancellation()
        do {
            let answer = try await transport.call(method: method, params: body)
            guard let object = try JSONSerialization.jsonObject(with: answer) as? [String: Any] else {
                throw ProviderError.refused("the engine's answer is not an object")
            }
            return object
        } catch let failure as EngineTransportFailure {
            throw Self.classify(failure)
        } catch let error as ProviderError {
            throw error
        } catch {
            throw ProviderError.refused("the engine's answer is not JSON")
        }
    }

    /// The engine's error codes as the provider sees them. `locked` and an unreachable engine are "this path cannot answer":
    /// another path may. Everything else is a refusal, and a missing credential is `recordNotFound`.
    static func classify(_ failure: EngineTransportFailure) -> ProviderError {
        switch failure {
        case .unreachable:
            return .unavailable
        case .hostNotVerified:
            return .refused("the process that answered is not the engine")
        case .service(let code):
            switch code {
            case "locked", "no_vault", "service_unavailable", "connection_closed", "request_timeout":
                return .unavailable
            case "no_credential":
                return .recordNotFound
            default:
                // denied, forbidden, request_not_allowed, unauthenticated, invalid, credential_excluded,
                // unsupported_algorithm and anything unknown.
                return .refused(code)
            }
        }
    }

    private static func binary(_ object: [String: Any], _ key: String) -> Data? {
        guard let text = object[key] as? String else { return nil }
        return Base64URL.decode(text)
    }

    private static func transactionID() -> String {
        UUID().uuidString.lowercased().replacingOccurrences(of: "-", with: "")
    }
}

/// Tries `primary`; when it says it cannot answer (`ProviderError.unavailable`), asks `fallback`. A refusal, a stale record
/// or a person's cancellation is final: it is never retried on another path, so a "no" cannot be shopped around.
public struct FallbackBackend: MasterPasswordBackend {
    private let primary: CredentialBackend
    private let fallback: CredentialBackend

    public init(primary: CredentialBackend, fallback: CredentialBackend) {
        self.primary = primary
        self.fallback = fallback
    }

    /// The typed password opens the vault copy, which is the fallback.
    public func session(password: String) throws -> MasterPasswordSession {
        guard let copy = fallback as? any MasterPasswordBackend else { throw ProviderError.needsApp(.deviceUnlockOff) }
        return try copy.session(password: password)
    }

    private func attempt<T>(_ first: () async throws -> T, _ second: () async throws -> T) async throws -> T {
        do {
            return try await first()
        } catch let error as ProviderError where error.allowsFallback {
            try Task.checkCancellation()
            return try await second()
        }
    }

    public func fillPassword(_ request: PasswordFillRequest) async throws -> PasswordFill {
        try await attempt({ try await primary.fillPassword(request) }, { try await fallback.fillPassword(request) })
    }

    public func assertPasskey(_ request: PasskeyAssertRequest) async throws -> PasskeyAssertion {
        try await attempt({ try await primary.assertPasskey(request) }, { try await fallback.assertPasskey(request) })
    }

    public func registerPasskey(_ request: PasskeyRegistrationRequest) async throws -> PasskeyRegistration {
        try await attempt({ try await primary.registerPasskey(request) }, { try await fallback.registerPasskey(request) })
    }

    public func signInChoices(forServiceURLs serviceURLs: [String], rpID: String,
                              allowed: [Data]) async throws -> VaultSignInChoices {
        // The vault copy first, unlike the calls around it: the engine has no call that lists passkeys, so its answer would
        // leave them out. Without a copy its passwords are what there is to offer.
        do {
            return try await fallback.signInChoices(forServiceURLs: serviceURLs, rpID: rpID, allowed: allowed)
        } catch let error as ProviderError where error.allowsFallback || error == .needsApp(.notEnrolled) {
            try Task.checkCancellation()
            return try await primary.signInChoices(forServiceURLs: serviceURLs, rpID: rpID, allowed: allowed)
        }
    }

    public func passwordCandidates(forServiceURLs serviceURLs: [String]) async throws -> [PasswordIdentityRecord] {
        try await attempt({ try await primary.passwordCandidates(forServiceURLs: serviceURLs) },
                          { try await fallback.passwordCandidates(forServiceURLs: serviceURLs) })
    }

    public func loginEntries(forServiceURLs serviceURLs: [String], codesOnly: Bool) async throws -> [LoginEntry] {
        try await attempt({ try await primary.loginEntries(forServiceURLs: serviceURLs, codesOnly: codesOnly) },
                          { try await fallback.loginEntries(forServiceURLs: serviceURLs, codesOnly: codesOnly) })
    }

    public func oneTimeCode(recordID: String, serviceURL: String) async throws -> String {
        try await attempt({ try await primary.oneTimeCode(recordID: recordID, serviceURL: serviceURL) },
                          { try await fallback.oneTimeCode(recordID: recordID, serviceURL: serviceURL) })
    }

    public func savePassword(_ request: PasswordSaveRequest) async throws -> String {
        try await attempt({ try await primary.savePassword(request) }, { try await fallback.savePassword(request) })
    }

    public func savePasswordOrOfferUpdate(_ request: PasswordSaveRequest) async throws -> PasswordSaveOutcome {
        try await attempt({ try await primary.savePasswordOrOfferUpdate(request) },
                          { try await fallback.savePasswordOrOfferUpdate(request) })
    }

    public func updatePassword(_ request: PasswordSaveRequest,
                               replacing candidate: PasswordUpdateCandidate) async throws -> String {
        try await attempt({ try await primary.updatePassword(request, replacing: candidate) },
                          { try await fallback.updatePassword(request, replacing: candidate) })
    }
}
