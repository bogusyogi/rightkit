import Foundation

// The vocabulary of a credential provider: what a fill asks for, what a backend answers, and the one error type the
// controller maps onto the system's extension errors. No Apple framework is imported here.

/// Why a request cannot be served without the host app.
public enum NeedsAppReason: String, Equatable, Sendable {
    /// There is no vault copy or no stored root key yet: the app has not been set up for AutoFill on this device.
    case notEnrolled
    /// The root key no longer opens the vault copy (the vault was re-keyed or the file replaced).
    case vaultKeyMismatch
    /// The biometric set changed (`.biometryCurrentSet` invalidated the stored key) or the key item is gone.
    case biometricsChanged
    /// The engine is not running or is locked, and no vault copy is enrolled as a fallback.
    case engineUnavailable
    /// A passkey is being created on a path that has no single writer for the vault (iOS: the app is the writer).
    case registrationOnThisPath
}

public enum ProviderError: Error, Equatable, Sendable {
    /// The person dismissed the verification prompt.
    case userCancelled
    /// Biometrics are not available or not enrolled, or the person failed them.
    case verificationFailed
    /// The request needs the host app first.
    case needsApp(NeedsAppReason)
    /// The identity names a record or credential the vault does not hold (the identity store is stale).
    case recordNotFound
    /// A definite refusal (origin mismatch, user mismatch, the core said no, the answer did not match the request).
    /// Never retried on another path.
    case refused(String)
    /// This path cannot answer now (the engine is not running or is locked). Another path may.
    case unavailable
    /// Something failed that is not a refusal and not the person's doing.
    case failed(String)

    /// True when another backend may be tried. A refusal is never retried elsewhere.
    public var allowsFallback: Bool {
        switch self {
        case .unavailable: return true
        default: return false
        }
    }
}

public struct PasswordFillRequest: Equatable, Sendable {
    public let recordID: String
    /// The exact service the password is for, as a URL (`https://host[:port]`). The vault compares it with the saved
    /// origins of the item exactly.
    public let serviceURL: String
    /// The user name the identity named; the vault refuses a record whose user name differs.
    public let expectedUser: String?

    public init(recordID: String, serviceURL: String, expectedUser: String?) {
        self.recordID = recordID
        self.serviceURL = serviceURL
        self.expectedUser = expectedUser
    }
}

public struct PasswordFill: Equatable, Sendable {
    public let user: String
    public let password: String

    public init(user: String, password: String) {
        self.user = user
        self.password = password
    }
}

public struct PasskeyAssertRequest: Equatable, Sendable {
    public let rpID: String
    public let clientDataHash: Data
    public let credentialID: Data
    /// The user handle of the identity the system chose, when it gave one. An answer for another user is refused.
    public let expectedUserHandle: Data?

    public init(rpID: String, clientDataHash: Data, credentialID: Data, expectedUserHandle: Data?) {
        self.rpID = rpID
        self.clientDataHash = clientDataHash
        self.credentialID = credentialID
        self.expectedUserHandle = expectedUserHandle
    }
}

public struct PasskeyAssertion: Equatable, Sendable {
    public let credentialID: Data
    public let authenticatorData: Data
    /// ASN.1 DER ECDSA.
    public let signature: Data
    public let userHandle: Data

    public init(credentialID: Data, authenticatorData: Data, signature: Data, userHandle: Data) {
        self.credentialID = credentialID
        self.authenticatorData = authenticatorData
        self.signature = signature
        self.userHandle = userHandle
    }
}

public struct PasskeyRegistrationRequest: Equatable, Sendable {
    public let rpID: String
    public let clientDataHash: Data
    public let userName: String
    public let userHandle: Data
    /// COSE algorithm identifiers the relying party accepts, as the system reports them. ES256 is -7.
    public let supportedAlgorithms: [Int]

    public init(rpID: String, clientDataHash: Data, userName: String, userHandle: Data, supportedAlgorithms: [Int]) {
        self.rpID = rpID
        self.clientDataHash = clientDataHash
        self.userName = userName
        self.userHandle = userHandle
        self.supportedAlgorithms = supportedAlgorithms
    }
}

public struct PasskeyRegistration: Equatable, Sendable {
    public let credentialID: Data
    public let attestationObject: Data

    public init(credentialID: Data, attestationObject: Data) {
        self.credentialID = credentialID
        self.attestationObject = attestationObject
    }
}

/// One way to serve a request. A vault-copy path reads the sealed copy; an engine path asks the running engine, with the
/// vault copy as the fallback when the engine cannot answer.
public protocol CredentialBackend: Sendable {
    /// Password fill. The answer has been checked by the vault against the exact origin and user.
    func fillPassword(_ request: PasswordFillRequest) async throws -> PasswordFill
    /// Passkey assertion. Checked again by the caller (`VerifiedBackend`) before anything is handed to the system.
    func assertPasskey(_ request: PasskeyAssertRequest) async throws -> PasskeyAssertion
    /// Passkey creation. A path with no single writer throws `.needsApp(.registrationOnThisPath)`.
    func registerPasskey(_ request: PasskeyRegistrationRequest) async throws -> PasskeyRegistration
    /// Logins saved for exactly one of `serviceURLs`, for the credential list the person picks from.
    func passwordCandidates(forServiceURLs serviceURLs: [String]) async throws -> [PasswordIdentityRecord]
}

/// Proves the person is present and verified for one request: biometrics, or the account password on a Mac. It is called
/// before a backend that holds no biometric gate of its own (the engine) is asked to sign.
public protocol UserVerifier: Sendable {
    func verify(reason: String) async throws
}
