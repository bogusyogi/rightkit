import CryptoKit
import Foundation

// Native verification of what a backend answers, run before anything is handed to the system. A backend that is wrong, or
// is something other than the engine it claims to be, must not produce an answer that merely looks right: the authenticator
// data must bind to the relying party the system asked about, report that the person was verified, and carry credential data
// exactly when this is a creation; the credential must be the one chosen; the user handle must be the identity's.

public enum AuthenticatorDataCheck {
    static let flagUserPresent: UInt8 = 0x01
    static let flagUserVerified: UInt8 = 0x04
    static let flagAttested: UInt8 = 0x40
    /// `rpIdHash (32) || flags (1) || signCount (4)`.
    static let minimumLength = 37

    /// Throws `ProviderError.refused` unless `data` binds to `rpID`, reports UP and UV, and has the attested-credential
    /// flag exactly when `creation` is true. Returns nothing: the caller keeps using the same bytes it checked.
    public static func verify(_ data: Data, rpID: String, creation: Bool) throws {
        let bytes = [UInt8](data)
        guard bytes.count >= minimumLength else { throw ProviderError.refused("authenticator data too short") }
        // An internationalised relying party reaches the extension as punycode; anything else cannot be checked here.
        guard rpID.utf8.allSatisfy({ $0 < 0x80 }) else { throw ProviderError.refused("relying party is not ASCII") }
        let expected = Array(SHA256.hash(data: Data(rpID.lowercased().utf8)))
        guard Array(bytes[0..<32]) == expected else { throw ProviderError.refused("authenticator data is for another relying party") }
        let flags = bytes[32]
        guard flags & flagUserPresent != 0, flags & flagUserVerified != 0 else {
            throw ProviderError.refused("authenticator data does not report user verification")
        }
        guard (flags & flagAttested != 0) == creation else {
            throw ProviderError.refused("authenticator data has the wrong attested-credential flag")
        }
    }

    /// For a creation: the credential id inside the attested credential data (`aaguid (16) || idLen (2) || id`, after the
    /// 37-byte header), or nil when it is malformed.
    public static func attestedCredentialID(_ data: Data) -> Data? {
        let bytes = [UInt8](data)
        guard bytes.count >= minimumLength + 18 else { return nil }
        let length = Int(bytes[53]) << 8 | Int(bytes[54])
        guard length > 0, bytes.count >= 55 + length else { return nil }
        return Data(bytes[55..<(55 + length)])
    }
}

public enum AssertionCheck {
    /// An ES256 DER signature is a SEQUENCE of at most 72 bytes.
    static let maximumSignatureLength = 72
    static let minimumSignatureLength = 8

    /// Refuses an assertion that is not exactly for `request`.
    public static func verify(_ assertion: PasskeyAssertion, for request: PasskeyAssertRequest) throws {
        guard assertion.credentialID == request.credentialID else {
            throw ProviderError.refused("assertion is for another credential")
        }
        try AuthenticatorDataCheck.verify(assertion.authenticatorData, rpID: request.rpID, creation: false)
        let signature = [UInt8](assertion.signature)
        guard signature.first == 0x30, signature.count >= minimumSignatureLength,
              signature.count <= maximumSignatureLength
        else { throw ProviderError.refused("signature is not a DER ECDSA value") }
        guard !assertion.userHandle.isEmpty else { throw ProviderError.refused("assertion has no user handle") }
        if let expected = request.expectedUserHandle, expected != assertion.userHandle {
            throw ProviderError.refused("assertion is for another user")
        }
    }

    /// Refuses a registration whose authenticator data is not for `request` or does not carry the credential it names.
    public static func verify(_ registration: PasskeyRegistration, authenticatorData: Data,
                              for request: PasskeyRegistrationRequest) throws {
        try AuthenticatorDataCheck.verify(authenticatorData, rpID: request.rpID, creation: true)
        guard let attested = AuthenticatorDataCheck.attestedCredentialID(authenticatorData),
              attested == registration.credentialID
        else { throw ProviderError.refused("registration names another credential") }
        // The AAGUID is all zero until the provider registers one; a creation that claims another is not released.
        guard [UInt8](authenticatorData)[37..<53].allSatisfy({ $0 == 0 }) else {
            throw ProviderError.refused("registration carries an unexpected AAGUID")
        }
    }
}

/// `{"fmt":"none","attStmt":{},"authData":<bytes>}` in canonical CTAP2 CBOR (keys ordered by length, then bytes). The
/// provider never fakes an attestation, so every credential it creates is `none`.
public enum AttestationObject {
    public static func none(authenticatorData: Data) -> Data {
        var out = Data([0xA3])
        out.append(0x63)
        out.append(contentsOf: Array("fmt".utf8))
        out.append(0x64)
        out.append(contentsOf: Array("none".utf8))
        out.append(0x67)
        out.append(contentsOf: Array("attStmt".utf8))
        out.append(0xA0)
        out.append(0x68)
        out.append(contentsOf: Array("authData".utf8))
        out.append(contentsOf: byteStringHeader(count: authenticatorData.count))
        out.append(authenticatorData)
        return out
    }

    static func byteStringHeader(count: Int) -> [UInt8] {
        if count < 24 { return [0x40 | UInt8(count)] }
        if count < 0x100 { return [0x58, UInt8(count)] }
        if count < 0x1_0000 { return [0x59, UInt8(count >> 8), UInt8(count & 0xFF)] }
        return [0x5A, UInt8((count >> 24) & 0xFF), UInt8((count >> 16) & 0xFF), UInt8((count >> 8) & 0xFF), UInt8(count & 0xFF)]
    }
}

/// Wraps a backend so fills and assertions are checked against their request before they are returned. A registration is
/// only checked for its request here; the backend that makes it must check its authenticator data. The controller only
/// ever holds a `VerifiedBackend`.
public struct VerifiedBackend: CredentialBackend {
    private let inner: CredentialBackend

    public init(_ inner: CredentialBackend) {
        self.inner = inner
    }

    public func fillPassword(_ request: PasswordFillRequest) async throws -> PasswordFill {
        let fill = try await inner.fillPassword(request)
        // The vault already matched origin and user; a backend that answers for another user, or with nothing, is refused.
        if let expected = request.expectedUser, expected != fill.user {
            throw ProviderError.refused("password is for another user")
        }
        guard !fill.password.isEmpty else { throw ProviderError.refused("empty password") }
        return fill
    }

    public func assertPasskey(_ request: PasskeyAssertRequest) async throws -> PasskeyAssertion {
        guard request.clientDataHash.count == 32, !request.credentialID.isEmpty, !request.rpID.isEmpty else {
            throw ProviderError.refused("malformed passkey request")
        }
        let assertion = try await inner.assertPasskey(request)
        try AssertionCheck.verify(assertion, for: request)
        return assertion
    }

    public func registerPasskey(_ request: PasskeyRegistrationRequest) async throws -> PasskeyRegistration {
        guard request.clientDataHash.count == 32, !request.userHandle.isEmpty, !request.rpID.isEmpty else {
            throw ProviderError.refused("malformed passkey request")
        }
        guard request.supportedAlgorithms.isEmpty || request.supportedAlgorithms.contains(-7) else {
            throw ProviderError.refused("relying party does not accept ES256")
        }
        // Authenticator data is checked inside the backend that holds it (the attestation object wraps it).
        return try await inner.registerPasskey(request)
    }

    public func signInChoices(forServiceURLs serviceURLs: [String], rpID: String,
                              allowed: [Data]) async throws -> VaultSignInChoices {
        try await inner.signInChoices(forServiceURLs: serviceURLs, rpID: rpID, allowed: allowed)
    }

    public func passwordCandidates(forServiceURLs serviceURLs: [String]) async throws -> [PasswordIdentityRecord] {
        try await inner.passwordCandidates(forServiceURLs: serviceURLs)
    }

    public func loginEntries(forServiceURLs serviceURLs: [String], codesOnly: Bool) async throws -> [LoginEntry] {
        try await inner.loginEntries(forServiceURLs: serviceURLs, codesOnly: codesOnly)
    }

    public func oneTimeCode(recordID: String, serviceURL: String) async throws -> String {
        let code = try await inner.oneTimeCode(recordID: recordID, serviceURL: serviceURL)
        guard !code.isEmpty else { throw ProviderError.refused("empty code") }
        return code
    }

    public func savePassword(_ request: PasswordSaveRequest) async throws -> String {
        try Self.saveable(request)
        return try await inner.savePassword(request)
    }

    public func savePasswordOrOfferUpdate(_ request: PasswordSaveRequest) async throws -> PasswordSaveOutcome {
        try Self.saveable(request)
        return try await inner.savePasswordOrOfferUpdate(request)
    }

    public func updatePassword(_ request: PasswordSaveRequest,
                               replacing candidate: PasswordUpdateCandidate) async throws -> String {
        try Self.saveable(request)
        return try await inner.updatePassword(request, replacing: candidate)
    }

    private static func saveable(_ request: PasswordSaveRequest) throws {
        guard !request.password.isEmpty, !request.serviceURL.isEmpty else {
            throw ProviderError.refused("nothing to save")
        }
    }
}
