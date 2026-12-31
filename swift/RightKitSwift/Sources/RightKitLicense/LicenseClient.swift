import CryptoKit
import Foundation
import os
import RightKitCredentials
#if canImport(Combine)
import Combine
#endif
import Security
#if canImport(UIKit)
import UIKit
#endif

/// Entitlements returned beside a server-issued signed token.
public struct LicenseEntitlements: Codable, Equatable, Sendable {
    public let v: Int
    public let tier: String?
    public let features: [String]

    public init(v: Int = 1, tier: String? = nil, features: [String] = []) {
        self.v = v
        self.tier = tier
        self.features = features
    }

    public var isPro: Bool { tier == "pro" }
    public func hasFeature(_ feature: String) -> Bool { features.contains(feature) }
}

/// Raw activation response. Server response fields are optional because legacy endpoints omit
/// newer lifecycle metadata; authorization always comes from `signedToken` when present.
public struct LicenseServerResponse: Codable, Equatable, Sendable {
    public var ok: Bool?
    public var status: String?
    public var message: String?
    public var activationToken: String?
    public var licenseId: String?
    public var validUntil: String?
    public var signedToken: String?
    public var licenseKind: String?
    public var entitlementStage: String?
    public var licenseIssuedAt: String?
    public var confirmationDueAt: String?
    public var entitlements: LicenseEntitlements?
    public var lease: LicenseLeaseEnvelope?
    public var error: String?
    /// Optional elaboration some endpoints send beside `error`.
    public var detail: String?

    public init(
        ok: Bool? = nil, status: String? = nil, message: String? = nil, activationToken: String? = nil,
        licenseId: String? = nil, validUntil: String? = nil, signedToken: String? = nil,
        licenseKind: String? = nil, entitlementStage: String? = nil, licenseIssuedAt: String? = nil,
        confirmationDueAt: String? = nil, entitlements: LicenseEntitlements? = nil,
        lease: LicenseLeaseEnvelope? = nil, error: String? = nil, detail: String? = nil,
    ) {
        self.ok = ok; self.status = status; self.message = message; self.activationToken = activationToken
        self.licenseId = licenseId; self.validUntil = validUntil; self.signedToken = signedToken
        self.licenseKind = licenseKind; self.entitlementStage = entitlementStage
        self.licenseIssuedAt = licenseIssuedAt; self.confirmationDueAt = confirmationDueAt
        self.entitlements = entitlements; self.lease = lease; self.error = error; self.detail = detail
    }

    /// The server's `error` text with its `detail` appended when present (`"error: detail"`), or
    /// whichever of the two is non-empty; nil when neither is.
    public var errorText: String? { LicenseServerResponse.errorText(error: error, detail: detail) }

    static func errorText(error: String?, detail: String?) -> String? {
        let parts = [error, detail].compactMap { $0?.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        return parts.isEmpty ? nil : parts.joined(separator: ": ")
    }
}

/// Device-local cached license. The raw key is retained only when the server did not issue an
/// activation token; once a token exists, `key` is cleared.
public struct StoredLicense: Codable, Equatable, Sendable {
    public var status: String
    public var deviceId: String
    public var key: String?
    public var activationToken: String?
    public var licenseId: String?
    public var validUntil: String?
    public var entitlements: LicenseEntitlements?
    public var message: String?
    public var activatedAt: String?
    public var lastRefreshedAt: String?
    public var signedToken: String?
    public var licenseKind: String?
    public var entitlementStage: String?
    public var licenseIssuedAt: String?
    public var confirmationDueAt: String?
    public var leaseId: String?
    public var leaseGeneration: Int?
    public var leaseExpiresAtUnix: Int64?
    public var leaseGraceSeconds: Int64?
    public var entitlementScope: String?

    public init(
        status: String = "none", deviceId: String, key: String? = nil,
        activationToken: String? = nil, licenseId: String? = nil, validUntil: String? = nil,
        entitlements: LicenseEntitlements? = nil, message: String? = nil,
        activatedAt: String? = nil, lastRefreshedAt: String? = nil, signedToken: String? = nil,
        licenseKind: String? = nil, entitlementStage: String? = nil,
        licenseIssuedAt: String? = nil, confirmationDueAt: String? = nil,
        leaseId: String? = nil, leaseGeneration: Int? = nil,
        leaseExpiresAtUnix: Int64? = nil, leaseGraceSeconds: Int64? = nil,
        entitlementScope: String? = nil,
    ) {
        self.status = status; self.deviceId = deviceId; self.key = key
        self.activationToken = activationToken; self.licenseId = licenseId
        self.validUntil = validUntil; self.entitlements = entitlements; self.message = message
        self.activatedAt = activatedAt; self.lastRefreshedAt = lastRefreshedAt
        self.signedToken = signedToken; self.licenseKind = licenseKind
        self.entitlementStage = entitlementStage; self.licenseIssuedAt = licenseIssuedAt
        self.confirmationDueAt = confirmationDueAt; self.leaseId = leaseId
        self.leaseGeneration = leaseGeneration; self.leaseExpiresAtUnix = leaseExpiresAtUnix
        self.leaseGraceSeconds = leaseGraceSeconds; self.entitlementScope = entitlementScope
    }

    /// Signature, app, device and expiry check of the stored token. Does NOT look at `status`; use
    /// ``authorizedClaims(publicKeyBase64url:app:deviceId:now:requireActiveStatus:acceptedTokenVersions:)``
    /// to gate features. `acceptedTokenVersions` is passed to ``LicenseVerifier/verify(token:app:deviceId:now:acceptedVersions:)``.
    public func verifiedClaims(
        publicKeyBase64url: String, app: String, now: Int = Int(Date().timeIntervalSince1970),
        acceptedTokenVersions: Set<Int> = LicenseVerifier.defaultAcceptedVersions
    ) -> LicenseClaims? {
        guard let signedToken else { return nil }
        let verificationDevice = leaseId == nil ? deviceId : LicenseActivationClient.deviceIDHash(deviceId)
        guard let claims = try? LicenseVerifier(publicKeyBase64url: publicKeyBase64url).verify(
            token: signedToken, app: app, deviceId: verificationDevice, now: now, acceptedVersions: acceptedTokenVersions
        ) else { return nil }
        guard entitlementScope == nil || entitlementScope == claims.scope else { return nil }
        return claims
    }

    public func isProCandidate(
        publicKeyBase64url: String, app: String, now: Int = Int(Date().timeIntervalSince1970),
        acceptedTokenVersions: Set<Int> = LicenseVerifier.defaultAcceptedVersions
    ) -> Bool {
        verifiedClaims(publicKeyBase64url: publicKeyBase64url, app: app, now: now, acceptedTokenVersions: acceptedTokenVersions)?.isPro == true
    }
}

/// Signed renewable device lease returned by lease endpoints.
public struct LicenseLeaseEnvelope: Codable, Equatable, Sendable {
    public let leaseId: String
    public let deviceIdHash: String
    public let pool: String
    public let issuedAt: String
    public let expiresAt: String
    public let graceSeconds: Int64
    public let generation: Int
    /// The signed entitlement token. Optional: a continuity-bridge response may carry an envelope
    /// without one. It is not part of the signed canonical JSON, and a record built from an envelope
    /// without it has no `signedToken`, so it never authorizes Pro (fail closed).
    public let entitlement: String?
    public let signature: String?
    public let entitlementScope: String?

    public init(
        leaseId: String, deviceIdHash: String, pool: String, issuedAt: String, expiresAt: String,
        graceSeconds: Int64, generation: Int, entitlement: String?, signature: String? = nil,
        entitlementScope: String? = nil,
    ) {
        self.leaseId = leaseId; self.deviceIdHash = deviceIdHash; self.pool = pool
        self.issuedAt = issuedAt; self.expiresAt = expiresAt; self.graceSeconds = graceSeconds
        self.generation = generation; self.entitlement = entitlement; self.signature = signature
        self.entitlementScope = entitlementScope
    }

    public func canonicalJSON() -> String {
        func quote(_ value: String) -> String {
            var result = "\""
            for scalar in value.unicodeScalars {
                switch scalar {
                case "\"": result += "\\\""
                case "\\": result += "\\\\"
                case "\n": result += "\\n"
                case "\r": result += "\\r"
                case "\t": result += "\\t"
                default:
                    if scalar.value < 0x20 { result += String(format: "\\u%04x", scalar.value) }
                    else { result.unicodeScalars.append(scalar) }
                }
            }
            return result + "\""
        }
        var result = "{\"leaseId\":\(quote(leaseId)),\"deviceIdHash\":\(quote(deviceIdHash)),\"pool\":\(quote(pool)),\"issuedAt\":\(quote(issuedAt)),\"expiresAt\":\(quote(expiresAt)),\"graceSeconds\":\(graceSeconds),\"generation\":\(generation)"
        if let entitlementScope { result += ",\"entitlementScope\":\(quote(entitlementScope))" }
        return result + "}"
    }

    /// Fail-closed scope check: a missing scope (legacy full rights) passes; a present scope must be
    /// in `allowed`, otherwise ``LicenseScopeError/unsupportedEntitlementScope(_:)`` is thrown.
    public func validateEntitlementScope(allowed: Set<String> = LicenseEntitlementScope.mobileCompatible) throws {
        guard let entitlementScope else { return }
        guard allowed.contains(entitlementScope) else { throw LicenseScopeError.unsupportedEntitlementScope(entitlementScope) }
    }

    public func verifySignature(publicKey: Curve25519.Signing.PublicKey) throws {
        guard let signature, let bytes = Data(base64urlEncoded: signature) else {
            throw LicenseError.malformedLeaseSignature
        }
        guard publicKey.isValidSignature(bytes, for: Data(canonicalJSON().utf8)) else {
            throw LicenseError.badLeaseSignature
        }
    }
}

/// Entitlement scopes the server signs into tokens (`entitlement_scope`) and lease envelopes
/// (`entitlementScope`). Absent means legacy full rights.
public enum LicenseEntitlementScope {
    public static let full = "full"
    public static let mobile = "mobile"
    /// Scopes an iOS/iPadOS app may consume.
    public static let mobileCompatible: Set<String> = [full, mobile]
}

/// Raised by ``LicenseLeaseEnvelope/validateEntitlementScope(allowed:)``. A separate type from
/// ``LicenseError`` so adding it cannot break an exhaustive `switch` over ``LicenseError``.
public enum LicenseScopeError: Error, Equatable, Sendable, LocalizedError {
    case unsupportedEntitlementScope(String)

    public var errorDescription: String? {
        switch self {
        case .unsupportedEntitlementScope: return "The device lease has an unsupported entitlement scope."
        }
    }
}

/// Raised by ``LicenseActivationClient/activateLease(key:deviceLabel:)`` when a 2xx response lacks
/// its lease or activation token but the server explained why (`error`, plus `detail` when present).
/// Without that text the generic ``LicenseError/invalidResponse`` is thrown, as before. A separate
/// type so adding it cannot break an exhaustive `switch` over ``LicenseError``.
public enum LicenseResponseError: Error, Equatable, Sendable, LocalizedError {
    case incomplete(String)

    public var errorDescription: String? {
        switch self {
        case let .incomplete(text): return text
        }
    }
}

public enum LicenseStorageError: Error, Equatable, Sendable {
    case keychain(OSStatus)
    case encoding
}

/// Async storage seam; production apps use `KeychainLicenseStore`, tests inject memory storage.
public protocol LicenseStore: Sendable {
    func load() async -> StoredLicense?
    func save(_ license: StoredLicense) async throws
    func remove() async throws
}

public final class InMemoryLicenseStore: LicenseStore, @unchecked Sendable {
    private let lock = NSLock()
    private var value: StoredLicense?

    public init(_ value: StoredLicense? = nil) { self.value = value }
    public func load() async -> StoredLicense? { lock.withLock { value } }
    public func save(_ license: StoredLicense) async throws { lock.withLock { value = license } }
    public func remove() async throws { lock.withLock { value = nil } }
}

/// Device-only Keychain persistence. `service` is caller-scoped so app and extension records do
/// not collide; no synchronizable item is used for a license or device id.
public struct KeychainLicenseStore: LicenseStore, Sendable {
    public let service: String
    public let account: String

    public init(service: String = "org.rightkit.license", account: String = "activation") {
        self.service = service; self.account = account
    }

    /// Serialises every Keychain operation of every store in the process. The bodies are
    /// synchronous (no await), so holding the lock never spans a suspension point; this closes the
    /// read-then-rewrite window in which a concurrent `remove()` could be undone.
    private static let lock = NSLock()

    /// The shared Keychain store (RightKitCredentials); `service` is the namespace, the account the key.
    /// Honours no guard variable: licence identity must never silently move to memory.
    private func secrets(accessibility: SecretsAccessibility = .afterFirstUnlockThisDeviceOnly) throws -> SecretsStore {
        try SecretsStore(namespace: service, environment: [:], backend: KeychainSecretsBackend(accessibility: accessibility))
    }

    private static func map(_ error: Error) -> Error {
        switch error as? SecretsError {
        case .keychain(let status)?: return LicenseStorageError.keychain(status)
        case .invalid?, .guarded?: return LicenseStorageError.keychain(errSecParam)
        case nil: return error
        }
    }

    public func load() async -> StoredLicense? { loadNow() }

    public func save(_ license: StoredLicense) async throws { try saveNow(license) }

    public func remove() async throws { try removeNow() }

    // Synchronous forms of the three operations. The Keychain calls are synchronous anyway; these
    // let an app with legacy synchronous call sites read and write the same record without
    // blocking a thread on an `async` call (a semaphore around `Task.detached` can deadlock when
    // the caller sits on the thread the task needs). They take the same process-wide lock.

    /// The stored record, or nil when absent or unreadable. Same read as ``load()``.
    public func loadNow() -> StoredLicense? {
        let found: Data? = Self.lock.withLock {
            guard let store = try? secrets(), let data = try? store.get(account) else { return nil }
            _ = try? store.reapplyAccessibility(account)
            return data
        }
        guard let data = found else { return nil }
        let decoder = JSONDecoder(); decoder.keyDecodingStrategy = .convertFromSnakeCase
        return try? decoder.decode(StoredLicense.self, from: data)
    }

    /// Same write as ``save(_:)``.
    public func saveNow(_ license: StoredLicense) throws {
        let encoder = JSONEncoder(); encoder.keyEncodingStrategy = .convertToSnakeCase
        guard let data = try? encoder.encode(license) else { throw LicenseStorageError.encoding }
        try Self.lock.withLock {
            do { try secrets().set(account, data) } catch { throw Self.map(error) }
        }
    }

    /// Same delete as ``remove()``.
    public func removeNow() throws {
        try Self.lock.withLock {
            do { try secrets().delete(account) } catch { throw Self.map(error) }
        }
    }

    /// Legacy non-throwing form. A Keychain failure cannot be reported through this signature, so
    /// it returns a value that may not have been persisted (the identity would then change on the
    /// next launch). Unsafe as licence identity: a token bound to a throw-away id never verifies
    /// again. Use ``requireDeviceID(account:)`` to have the failure surface.
    @available(*, deprecated, message: "Returns an unpersisted random id when the Keychain fails. Use requireDeviceID(account:), which throws, and fail closed.")
    public func deviceID(account: String = "device-id") -> String {
        Self.lock.withLock {
            guard let store = try? secrets() else { return UUID().uuidString }
            return legacyDeviceIDLocked(account: account, store: store)
        }
    }

    /// Under the lock. A corrupt stored id (empty or not UTF-8) is logged once and replaced in place, so the
    /// identity settles on the new persisted value. Only when that replacement also fails does it return a
    /// fallback, cached per process, so repeated calls agree instead of rotating per call.
    func legacyDeviceIDLocked(account: String, store: SecretsStore) -> String {
        do {
            return try deviceIDLocked(account: account, store: store)
        } catch LicenseError.corruptDeviceID {
            if CorruptDeviceIDState.shared.claimReport() {
                Self.log.error("stored license device id is corrupt; replacing it")
            }
            if let replaced = try? replaceCorruptDeviceIDLocked(account: account, store: store) { return replaced }
            return CorruptDeviceIDState.shared.fallback(for: "\(service)\u{1f}\(account)")
        } catch {
            return UUID().uuidString
        }
    }

    /// The persisted device id. Created and stored on first use (create-only, so two processes
    /// racing on first launch converge on one id). Throws ``LicenseStorageError/keychain(_:)`` when
    /// the Keychain read fails for any reason other than "not found" (a transient failure must not
    /// rotate the identity) or when the new id cannot be written (it would not survive the process).
    /// Throws ``LicenseError/corruptDeviceID`` when the stored value is empty or not valid UTF-8; nothing is rewritten.
    public func requireDeviceID(account: String = "device-id") throws -> String {
        try Self.lock.withLock {
            do { return try deviceIDLocked(account: account, store: try secrets()) } catch { throw Self.map(error) }
        }
    }

    /// What ``requireDeviceID(account:options:)`` does when the stored id is empty or not UTF-8.
    public enum CorruptDeviceIDPolicy: Sendable, Equatable {
        /// Throw ``LicenseError/corruptDeviceID``; nothing is rewritten (licence verification fails closed).
        case failClosed
        /// Replace the id in place with a fresh one (seeded when a seed is given) and keep going.
        case reseed
    }

    /// Options for ``requireDeviceID(account:options:)``.
    public struct DeviceIDOptions: Sendable {
        /// Supplies the id of a NEW install (e.g. `identifierForVendor`); nil or empty falls back to a random UUID.
        /// It is called only when no id exists yet, or to re-seed a corrupt one.
        public var seed: (@Sendable () -> String?)?
        /// Accessibility class of a newly written id.
        public var accessibility: SecretsAccessibility
        /// Rewrite the accessibility of an existing id on read. Off by default here: an existing item is
        /// never rewritten unless the caller asks. (The plain ``requireDeviceID(account:)`` keeps its
        /// historical rewrite to `afterFirstUnlockThisDeviceOnly`.)
        public var reapplyAccessibilityOnRead: Bool
        public var onCorrupt: CorruptDeviceIDPolicy

        public init(
            seed: (@Sendable () -> String?)? = nil,
            accessibility: SecretsAccessibility = .afterFirstUnlockThisDeviceOnly,
            reapplyAccessibilityOnRead: Bool = false,
            onCorrupt: CorruptDeviceIDPolicy = .failClosed
        ) {
            self.seed = seed; self.accessibility = accessibility
            self.reapplyAccessibilityOnRead = reapplyAccessibilityOnRead; self.onCorrupt = onCorrupt
        }
    }

    /// ``requireDeviceID(account:)`` with caller-chosen seed, accessibility class and corrupt-id policy
    /// (rightkit#702). With the defaults it differs from the plain form only in that it does not rewrite
    /// the accessibility of an existing item. Same throwing contract as the plain form; with
    /// ``CorruptDeviceIDPolicy/reseed`` a corrupt id is replaced instead of throwing.
    public func requireDeviceID(account: String = "device-id", options: DeviceIDOptions) throws -> String {
        try Self.lock.withLock {
            do {
                let store = try secrets(accessibility: options.accessibility)
                do {
                    return try deviceIDLocked(account: account, store: store, seed: options.seed, reapply: options.reapplyAccessibilityOnRead)
                } catch LicenseError.corruptDeviceID where options.onCorrupt == .reseed {
                    if CorruptDeviceIDState.shared.claimReport() {
                        Self.log.error("stored license device id is corrupt; re-seeding it")
                    }
                    return try replaceCorruptDeviceIDLocked(account: account, store: store, seed: options.seed)
                }
            } catch { throw Self.map(error) }
        }
    }

    func deviceIDLocked(
        account: String, store: SecretsStore, seed: (@Sendable () -> String?)? = nil, reapply: Bool = true
    ) throws -> String {
        if let data = try store.get(account) {
            let value = try Self.deviceIDText(data)
            if reapply { _ = try? store.reapplyAccessibility(account) }
            return value
        }
        let value = Self.freshDeviceID(seed)
        if try store.setIfAbsent(account, string: value) { return value }
        // Lost a cross-process race: the winner's id is the identity.
        guard let winner = try store.get(account) else { throw SecretsError.keychain(errSecItemNotFound) }
        return try Self.deviceIDText(winner)
    }

    /// Replaces a corrupt stored id: delete it, then a create-only write of a fresh id. Runs under the lock.
    func replaceCorruptDeviceIDLocked(account: String, store: SecretsStore, seed: (@Sendable () -> String?)? = nil) throws -> String {
        try store.delete(account)
        let value = Self.freshDeviceID(seed)
        if try store.setIfAbsent(account, string: value) { return value }
        guard let winner = try store.get(account) else { throw SecretsError.keychain(errSecItemNotFound) }
        return try Self.deviceIDText(winner)
    }

    private static func freshDeviceID(_ seed: (@Sendable () -> String?)?) -> String {
        if let seeded = seed?()?.trimmingCharacters(in: .whitespacesAndNewlines), !seeded.isEmpty { return seeded }
        return UUID().uuidString
    }

    private static func deviceIDText(_ data: Data) throws -> String {
        guard let value = String(data: data, encoding: .utf8), !value.isEmpty else { throw LicenseError.corruptDeviceID }
        return value
    }

    private static let log = Logger(subsystem: "org.rightkit.license", category: "device-id")

    /// Device-only accessibility: the item is excluded from backups and never migrates to another
    /// device, so a restored backup cannot carry a prior device binding.
    static var deviceOnlyAccessibility: CFString { kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly }

    func identity(service: String, account: String) -> [String: Any] {
        KeychainSecretsBackend().identity(namespace: service, key: account)
    }
}

/// Process-wide state for the corrupt-device-id path: the one-time report and the per-process fallback ids.
/// Guarded by its own lock; the callers also hold ``KeychainLicenseStore``'s lock.
private final class CorruptDeviceIDState: @unchecked Sendable {
    static let shared = CorruptDeviceIDState()
    private let lock = NSLock()
    private var reported = false
    private var fallbacks: [String: String] = [:]

    /// True exactly once per process.
    func claimReport() -> Bool {
        lock.withLock { () -> Bool in
            if reported { return false }
            reported = true
            return true
        }
    }

    func fallback(for key: String) -> String {
        lock.withLock { () -> String in
            if let existing = fallbacks[key] { return existing }
            let fresh = UUID().uuidString
            fallbacks[key] = fresh
            return fresh
        }
    }
}

/// Where the renewable device-lease endpoints (`.../pro/<app>/devices/lease[/renew|/remove]`) live
/// relative to ``LicenseClientConfiguration/baseURL`` (the legacy `/activate`, `/refresh`,
/// `/deactivate` base, e.g. `https://host/v1/licenses`).
public enum LicenseLeasePathStyle: Equatable, Sendable {
    /// The parent of `baseURL`: `https://host/v1/licenses` → `https://host/v1/pro/<app>/devices/lease`.
    /// This is the resolved form of RightKit's original `baseURL/../pro/<app>/...` (the default).
    case siblingOfBase
    /// Rooted at `baseURL`'s origin under `apiPrefix`, ignoring `baseURL`'s path:
    /// `.originRooted(apiPrefix: "/v1")` → `https://host/v1/pro/<app>/devices/lease`, which is how
    /// ScrapeRight's in-app client spells its absolute lease URLs.
    case originRooted(apiPrefix: String)
}

/// What ``LicenseActivationClient/refresh()`` does when the refresh request fails.
public enum LicenseRefreshErrorPolicy: Equatable, Sendable {
    /// Default (RightKit's original behaviour): a 4xx status, transport failure or unreadable
    /// response throws; any other HTTP status (5xx, 3xx…) returns the current record unchanged.
    case keepRecordOnServerError
    /// Every failure throws, including 5xx, so the caller can show it.
    case surfaceAll
    /// Every failure returns the current record unchanged (ScrapeRight's in-app client behaviour).
    case keepRecordOnAnyError
}

public struct LicenseClientConfiguration: Sendable {
    public let app: String
    public let baseURL: URL
    public let appVersion: String
    public let deviceID: @Sendable () -> String

    /// The device id, or ``LicenseError/corruptDeviceID`` when the provider returns an empty id. Activation and
    /// lease calls use this, so a failed read in an app's id closure refuses cleanly instead of sending `""`.
    public func requiredDeviceID() throws -> String {
        let id = deviceID()
        guard !id.isEmpty else { throw LicenseError.corruptDeviceID }
        return id
    }
    public let session: URLSession
    public let publicKeyBase64url: String?
    /// Sent as `deviceClass` on `activate` when set (ScrapeRight and HeardRight send `"iphone"`).
    /// Default nil: the field is omitted, as before.
    public let deviceClass: String?
    /// Whether lease issue/renew/remove bodies carry `appKey`. Default true (RightKit's original
    /// body); ScrapeRight's client omits it because the app is already in the lease path.
    public let includeAppKeyInLeaseBody: Bool
    /// See ``LicenseLeasePathStyle``. Default ``LicenseLeasePathStyle/siblingOfBase``.
    public let leasePathStyle: LicenseLeasePathStyle
    /// See ``LicenseRefreshErrorPolicy``. Default ``LicenseRefreshErrorPolicy/keepRecordOnServerError``.
    public let refreshErrorPolicy: LicenseRefreshErrorPolicy
    /// Whether Pro also requires the stored record's `status == "active"`. Default true (desktop
    /// `license.rs` requires it too). False: a verifying signed token alone is enough, as in
    /// ScrapeRight's original client. Used by ``LicenseController`` and ``StoredLicenseResolver``.
    public let requireActiveStatus: Bool
    /// Token `v` claims accepted. Default `[2]`; ScrapeRight passes `[1, 2]`. See
    /// ``LicenseVerifier/verify(token:app:deviceId:now:acceptedVersions:)`` for what v1 lacks.
    public let acceptedTokenVersions: Set<Int>
    /// Explicit refresh statuses (compared case-insensitively) that clear the signed token,
    /// entitlements and `validUntil`. Default ``defaultRevokingStatuses`` (`removed`, `revoked`).
    /// Any other status, and a 2xx body with neither `status` nor `ok`, keeps the token.
    public let revokingStatuses: Set<String>
    /// Envelope `entitlementScope`s `activateLease`/`renewLease` accept; anything else throws
    /// ``LicenseScopeError`` before storage. Default ``LicenseEntitlementScope/mobileCompatible``.
    public let allowedEntitlementScopes: Set<String>

    /// The refresh statuses that revoke by default: what ScrapeRight's and HeardRight's shipped iOS
    /// clients and HeardRight's desktop `refresh_license_and_reanchor_inner` treat as explicit
    /// revocation. `invalid` is deliberately absent: none of them clears the token for it.
    public static let defaultRevokingStatuses: Set<String> = ["removed", "revoked"]

    public init(
        app: String, baseURL: URL, appVersion: String = "0.0.0", deviceID: @escaping @Sendable () -> String,
        session: URLSession = .shared, publicKeyBase64url: String? = nil,
        deviceClass: String? = nil, includeAppKeyInLeaseBody: Bool = true,
        leasePathStyle: LicenseLeasePathStyle = .siblingOfBase,
        refreshErrorPolicy: LicenseRefreshErrorPolicy = .keepRecordOnServerError,
        requireActiveStatus: Bool = true,
        acceptedTokenVersions: Set<Int> = LicenseVerifier.defaultAcceptedVersions,
        revokingStatuses: Set<String> = LicenseClientConfiguration.defaultRevokingStatuses,
        allowedEntitlementScopes: Set<String> = LicenseEntitlementScope.mobileCompatible
    ) {
        self.app = app; self.baseURL = baseURL; self.appVersion = appVersion; self.deviceID = deviceID; self.session = session; self.publicKeyBase64url = publicKeyBase64url
        self.deviceClass = deviceClass; self.includeAppKeyInLeaseBody = includeAppKeyInLeaseBody
        self.leasePathStyle = leasePathStyle; self.refreshErrorPolicy = refreshErrorPolicy
        self.requireActiveStatus = requireActiveStatus; self.acceptedTokenVersions = acceptedTokenVersions
        self.revokingStatuses = revokingStatuses; self.allowedEntitlementScopes = allowedEntitlementScopes
    }

    /// The lease endpoint URL for `suffix` (`[]`, `["renew"]` or `["remove"]`), built from URL
    /// components. For ``LicenseLeasePathStyle/siblingOfBase`` it equals the standardized form of
    /// the original `baseURL.appendingPathComponent("../pro/<app>/devices/lease/...")`, except that
    /// it is sent without the `..` segment on the wire.
    func leaseURL(_ suffix: [String]) -> URL { devicesURL(["lease"] + suffix) }

    /// `.../pro/<app>/devices/<suffix>` under the same path rule as ``leaseURL(_:)``.
    func devicesURL(_ suffix: [String]) -> URL {
        var components = URLComponents(url: baseURL, resolvingAgainstBaseURL: true) ?? URLComponents()
        let prefix: [String]
        switch leasePathStyle {
        case .siblingOfBase:
            prefix = Array(components.path.split(separator: "/").map(String.init).dropLast())
        case let .originRooted(apiPrefix):
            prefix = apiPrefix.split(separator: "/").map(String.init)
        }
        components.path = "/" + (prefix + ["pro", app, "devices"] + suffix).joined(separator: "/")
        components.fragment = nil
        return components.url ?? baseURL
    }
}

/// A short-lived, single-use code that pairs a Windows desktop to an already-leased Apple device.
public struct WindowsLinkCode: Codable, Equatable, Sendable {
    public var code: String
    /// ISO-8601 expiry as sent by the server.
    public var expiresAt: String

    public init(code: String, expiresAt: String) { self.code = code; self.expiresAt = expiresAt }
}

/// What one refresh round trip proposes, before anything is saved. See
/// ``LicenseActivationClient/fetchRefresh(for:)``.
public struct LicenseRefreshResult: Sendable, Equatable {
    /// The record to publish: the refreshed record, or the starting record when nothing changed.
    public var license: StoredLicense
    /// The server answered 404/410: this device's lease is gone (the record is already marked `revoked`).
    public var deviceRemoved: Bool
    /// Whether `license` must be saved. False when the round trip changed nothing (no token, a
    /// tolerated server error, a renewal answer without a lease).
    public var shouldPersist: Bool

    public init(license: StoredLicense, deviceRemoved: Bool, shouldPersist: Bool) {
        self.license = license
        self.deviceRemoved = deviceRemoved
        self.shouldPersist = shouldPersist
    }
}

public extension LicenseActivationClient {
    typealias Configuration = LicenseClientConfiguration
}

/// Shared license client for activation, refresh, renewable leases and removal. It is transport
/// only: entitlement authority remains `LicenseVerifier` + `AccessResolver` at app composition.
public struct LicenseActivationClient: Sendable {
    public let configuration: LicenseClientConfiguration
    public let store: any LicenseStore

    public init(configuration: LicenseClientConfiguration, store: any LicenseStore) {
        self.configuration = configuration; self.store = store
    }

    public func load() async -> StoredLicense? { await store.load() }

    public func activate(key rawKey: String) async throws -> StoredLicense {
        let key = rawKey.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !key.isEmpty else { throw LicenseError.transport("Enter a license key first.") }
        let deviceId = try configuration.requiredDeviceID()
        var payload = ["app": configuration.app, "licenseKey": key, "deviceId": deviceId, "version": configuration.appVersion]
        if let deviceClass = configuration.deviceClass { payload["deviceClass"] = deviceClass }
        let body: LicenseServerResponse = try await post(path: "activate", payload: payload)
        let license = Self.license(from: body, deviceId: deviceId, key: key)
        try await store.save(license)
        return license
    }

    /// Refreshes a legacy (activation-token) record. Failures follow
    /// ``LicenseClientConfiguration/refreshErrorPolicy``. Lease-bound records renew through
    /// ``renewLease()`` instead (``LicenseController/refresh(silent:)`` routes them).
    public func refresh() async throws -> StoredLicense? {
        guard let current = await store.load(), let token = current.activationToken, !token.isEmpty else { return await store.load() }
        let result = try await fetchLegacyRefresh(for: current, activationToken: token)
        if result.shouldPersist { try await store.save(result.license) }
        return result.license
    }

    /// One refresh round trip for `current` that PERSISTS NOTHING: a lease-bound record renews, any
    /// other record goes through the legacy `refresh` call. The caller decides whether the answer
    /// is still wanted and saves `result.license` itself when `result.shouldPersist`. This is the
    /// compare-and-save seam: ``LicenseController`` checks, after the network wait, that no
    /// removal, activation or external write happened since the refresh started, and drops the
    /// answer otherwise. Failure handling is identical to ``refresh()`` and ``renewLease()``.
    public func fetchRefresh(for current: StoredLicense) async throws -> LicenseRefreshResult {
        if current.leaseId != nil { return try await fetchLeaseRenewal(for: current) }
        guard let token = current.activationToken, !token.isEmpty else {
            return LicenseRefreshResult(license: current, deviceRemoved: false, shouldPersist: false)
        }
        return try await fetchLegacyRefresh(for: current, activationToken: token)
    }

    /// The license by the server's last word, for a caller that asks what is allowed now. The answer
    /// counts also when it cannot be saved: a revocation the Keychain refuses to store still revokes.
    /// With no answer it is the stored record.
    func refreshedLicense() async -> StoredLicense? {
        guard let current = await store.load() else { return nil }
        let answer = try? await fetchRefresh(for: current)
        // An activation or a removal during the wait owns the record; the answer was about the old one.
        let latest = await store.load()
        guard let answer, Self.isSameLicense(latest, current) else { return latest }
        if answer.shouldPersist {
            do { try await store.save(answer.license) } catch {
                let kept = await store.load()
                if !Self.isSameLicense(kept, current) { return kept }
            }
        }
        return answer.license
    }

    /// The same lease, or the same activation of a record without one. A renewal that landed meanwhile
    /// changes the record, not the license, and does not outweigh a revocation of it.
    private static func isSameLicense(_ one: StoredLicense?, _ other: StoredLicense) -> Bool {
        guard let one, one.deviceId == other.deviceId, one.leaseId == other.leaseId else { return false }
        return other.leaseId != nil || one.activationToken == other.activationToken
    }

    private func fetchLegacyRefresh(for current: StoredLicense, activationToken token: String) async throws -> LicenseRefreshResult {
        let unchanged = LicenseRefreshResult(license: current, deviceRemoved: false, shouldPersist: false)
        let body: LicenseServerResponse
        do {
            body = try await post(path: "refresh", payload: ["app": configuration.app, "activationToken": token, "deviceId": current.deviceId])
        } catch {
            switch configuration.refreshErrorPolicy {
            case .surfaceAll: throw error
            case .keepRecordOnAnyError: return unchanged
            case .keepRecordOnServerError:
                guard let error = error as? LicenseError else { return unchanged }
                if case .serverStatus(let status, _) = error, !(400..<500).contains(status) { return unchanged }
                throw error
            }
        }
        let updated = Self.merged(
            current: current, body: body,
            refreshed: Self.license(from: body, deviceId: current.deviceId, key: current.key, activatedAt: current.activatedAt),
            revokingStatuses: configuration.revokingStatuses
        )
        return LicenseRefreshResult(license: updated, deviceRemoved: false, shouldPersist: true)
    }

    public func deactivate() async throws {
        if let current = await store.load(), let token = current.activationToken {
            _ = try? await post(path: "deactivate", payload: ["app": configuration.app, "activationToken": token]) as LicenseServerResponse
        }
        try await store.remove()
    }

    /// Deactivates a legacy activation by its original token, for a durable pending-removal queue.
    /// Never loads or touches the stored license. Returns only after the server accepted the
    /// call; any failure throws, so the caller acknowledges its queue entry on success alone.
    public func deactivate(activationToken: String) async throws {
        _ = try await post(path: "deactivate", payload: ["app": configuration.app, "activationToken": activationToken]) as LicenseServerResponse
    }

    public func activateLease(key: String, deviceLabel: String? = nil) async throws -> StoredLicense {
        let deviceId = try configuration.requiredDeviceID()
        let deviceHash = Self.deviceIDHash(deviceId)
        let platform = await Self.platform()
        var payload = leaseBody(["licenseKey": key.trimmingCharacters(in: .whitespacesAndNewlines), "deviceIdHash": deviceHash, "platform": platform])
        if let deviceLabel { payload["deviceLabel"] = deviceLabel }
        let body: LicenseServerResponse = try await post(url: configuration.leaseURL([]), payload: payload)
        guard let lease = body.lease, let token = body.activationToken else {
            if let text = body.errorText { throw LicenseResponseError.incomplete(text) }
            throw LicenseError.invalidResponse
        }
        // Signature, then scope (fail closed), both before anything is stored.
        let license = try verifiedLicense(from: lease, activationToken: token, deviceId: deviceId)
        try await store.save(license)
        return license
    }

    /// Renews the stored lease. Signature and scope are checked before anything is stored: an
    /// unsupported `entitlementScope` throws ``LicenseScopeError`` and leaves storage untouched; any
    /// other failure except 404/410 returns the current record unchanged; 404/410 stores the record
    /// as `revoked` with its token cleared.
    public func renewLease() async throws -> StoredLicense? {
        try await renewLeaseOutcome().license
    }

    /// ``renewLease()`` plus whether the server answered 404/410 (this device's lease is gone).
    func renewLeaseOutcome() async throws -> (license: StoredLicense?, deviceRemoved: Bool) {
        guard let current = await store.load(), current.leaseId != nil else { return (await store.load(), false) }
        let result = try await fetchLeaseRenewal(for: current)
        if result.shouldPersist {
            // A failed save of a renewed lease leaves the stored record as it was, as it always has;
            // a failed save of the 404/410 revocation still throws.
            do { try await store.save(result.license) } catch {
                if result.deviceRemoved { throw error }
                return (current, false)
            }
        }
        return (result.license, result.deviceRemoved)
    }

    /// The renewal round trip without the save. Signature and scope are verified before the result
    /// is offered; an unsupported scope throws ``LicenseScopeError``.
    private func fetchLeaseRenewal(for current: StoredLicense) async throws -> LicenseRefreshResult {
        let unchanged = LicenseRefreshResult(license: current, deviceRemoved: false, shouldPersist: false)
        guard let leaseId = current.leaseId else { return unchanged }
        let payload = leaseBody(["deviceIdHash": Self.deviceIDHash(current.deviceId), "leaseId": leaseId])
        do {
            let body: LicenseServerResponse = try await post(url: configuration.leaseURL(["renew"]), payload: payload)
            guard let lease = body.lease else { return unchanged }
            let renewed = try verifiedLicense(from: lease, activationToken: current.activationToken ?? "", deviceId: current.deviceId, activatedAt: current.activatedAt)
            return LicenseRefreshResult(license: renewed, deviceRemoved: false, shouldPersist: true)
        } catch let error as LicenseScopeError {
            throw error
        } catch let error as LicenseError {
            if case .serverStatus(let status, _) = error, status == 404 || status == 410 {
                var revoked = current; revoked.status = "revoked"; revoked.signedToken = nil; revoked.entitlements = nil; revoked.validUntil = nil
                return LicenseRefreshResult(license: revoked, deviceRemoved: true, shouldPersist: true)
            }
            return unchanged
        } catch { return unchanged }
    }

    /// Verifies the envelope signature against the configured key, then its scope against
    /// ``LicenseClientConfiguration/allowedEntitlementScopes``, then builds the record. Stores nothing.
    private func verifiedLicense(from lease: LicenseLeaseEnvelope, activationToken: String, deviceId: String, activatedAt: String? = nil) throws -> StoredLicense {
        try lease.verifySignature(publicKey: try leaseKey())
        try lease.validateEntitlementScope(allowed: configuration.allowedEntitlementScopes)
        return Self.license(from: lease, activationToken: activationToken, deviceId: deviceId, activatedAt: activatedAt)
    }

    public func removeLease() async throws {
        guard let current = await store.load(), let leaseId = current.leaseId else {
            try await deactivate()
            return
        }
        let payload = leaseBody(["deviceIdHash": Self.deviceIDHash(current.deviceId), "leaseId": leaseId])
        _ = try await post(url: configuration.leaseURL(["remove"]), payload: payload) as LicenseServerResponse
        try await store.remove()
    }

    /// Removes a lease by its original identity, for a durable pending-removal queue whose entry
    /// must survive device-identity or account changes. Sends exactly `deviceIdHash` and `leaseId`
    /// to the configured app's lease-removal endpoint: it never derives a hash from the current
    /// device, never loads or substitutes the stored license, and never touches the local
    /// activation. Returns only after the server accepted the removal; any failure throws, so the
    /// caller acknowledges its queue entry on success alone.
    public func removeLease(deviceIdHash: String, leaseId: String) async throws {
        let payload = leaseBody(["deviceIdHash": deviceIdHash, "leaseId": leaseId])
        _ = try await post(url: configuration.leaseURL(["remove"]), payload: payload) as LicenseServerResponse
    }

    /// One-time code a Windows desktop redeems to obtain its own lease from this already-entitled device
    /// (`POST /v1/pro/<app>/devices/windows-link/request`). Sends `activationToken`, `leaseId` and the
    /// device-id hash (never the raw id). Nothing is stored.
    public func requestWindowsLinkCode(activationToken: String, leaseId: String, deviceId: String) async throws -> WindowsLinkCode {
        guard !activationToken.isEmpty, !leaseId.isEmpty else { throw LicenseError.transport("Activate Pro on this device first.") }
        let payload = ["activationToken": activationToken, "leaseId": leaseId, "deviceIdHash": Self.deviceIDHash(deviceId)]
        let code: WindowsLinkCode = try await post(url: configuration.devicesURL(["windows-link", "request"]), payload: payload)
        guard !code.code.isEmpty else { throw LicenseError.invalidResponse }
        return code
    }

    /// ``requestWindowsLinkCode(activationToken:leaseId:deviceId:)`` for the stored lease record.
    /// Throws when no lease-bound activation is stored.
    public func requestWindowsLinkCode() async throws -> WindowsLinkCode {
        guard let record = await store.load(), let token = record.activationToken, let leaseId = record.leaseId else {
            throw LicenseError.transport("Activate Pro on this device first.")
        }
        return try await requestWindowsLinkCode(activationToken: token, leaseId: leaseId, deviceId: record.deviceId)
    }

    /// Adds `appKey` to a lease body unless the configuration opted out.
    private func leaseBody(_ fields: [String: String]) -> [String: String] {
        guard configuration.includeAppKeyInLeaseBody else { return fields }
        var body = fields; body["appKey"] = configuration.app
        return body
    }

    public static func license(from body: LicenseServerResponse, deviceId: String, key: String?, activatedAt: String? = nil) -> StoredLicense {
        StoredLicense(status: body.status ?? (body.ok == true ? "active" : "invalid"), deviceId: deviceId, key: body.activationToken == nil ? key : nil, activationToken: body.activationToken, licenseId: body.licenseId, validUntil: body.validUntil, entitlements: body.entitlements, message: body.message, activatedAt: activatedAt ?? ISO8601DateFormatter().string(from: Date()), lastRefreshedAt: ISO8601DateFormatter().string(from: Date()), signedToken: body.signedToken, licenseKind: body.licenseKind, entitlementStage: body.entitlementStage, licenseIssuedAt: body.licenseIssuedAt, confirmationDueAt: body.confirmationDueAt)
    }

    public static func deviceIDHash(_ deviceID: String) -> String {
        SHA256.hash(data: Data(deviceID.utf8)).map { String(format: "%02x", $0) }.joined()
    }

    /// The host's lease `platform` wire value. The lease server derives the seat pool from it
    /// (`macos` -> computer pool, `ios`/`ipados` -> mobile pool), so a Mac must not claim `ios`.
    /// `UIDevice` is main-actor state, so the idiom is read by hopping to the main actor instead of
    /// touching it from this nonisolated client.
    public static func platform() async -> String {
        #if canImport(UIKit) && !os(watchOS)
        return await mainActorPlatform()
        #elseif os(macOS)
        return LeasePlatform.wireValue(.mac)
        #else
        return LeasePlatform.wireValue(.phone)
        #endif
    }

    #if canImport(UIKit) && !os(watchOS)
    @MainActor private static func mainActorPlatform() -> String {
        switch UIDevice.current.userInterfaceIdiom {
        case .pad: LeasePlatform.wireValue(.pad)
        case .mac: LeasePlatform.wireValue(.mac)  // Mac Catalyst / "Designed for iPad" on a Mac
        default: LeasePlatform.wireValue(.phone)
        }
    }
    #endif

    private func leaseKey() throws -> Curve25519.Signing.PublicKey {
        guard let key = configuration.publicKeyBase64url else { throw LicenseError.malformedPublicKey }
        return try Curve25519.Signing.PublicKey(rawRepresentation: Data(base64urlEncoded: key) ?? Data())
    }

    private func post<T: Decodable>(path: String, payload: [String: String]) async throws -> T {
        try await post(url: configuration.baseURL.appendingPathComponent(path), payload: payload)
    }

    private func post<T: Decodable>(url: URL, payload: [String: String]) async throws -> T {
        var request = URLRequest(url: url); request.httpMethod = "POST"; request.timeoutInterval = 18
        request.setValue("application/json", forHTTPHeaderField: "Accept"); request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.httpBody = try JSONSerialization.data(withJSONObject: payload)
        let (data, response): (Data, URLResponse)
        do { (data, response) = try await configuration.session.data(for: request) } catch { throw LicenseError.transport(error.localizedDescription) }
        guard let http = response as? HTTPURLResponse else { throw LicenseError.invalidResponse }
        guard (200..<300).contains(http.statusCode) else { throw LicenseError.serverStatus(http.statusCode, Self.errorMessage(from: data)) }
        let decoder = JSONDecoder(); decoder.keyDecodingStrategy = .convertFromSnakeCase
        guard let decoded = try? decoder.decode(T.self, from: data) else { throw LicenseError.invalidResponse }
        return decoded
    }

    private static func errorMessage(from data: Data) -> String {
        guard let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return "" }
        if let message = object["message"] as? String { return message }
        return LicenseServerResponse.errorText(error: object["error"] as? String, detail: object["detail"] as? String) ?? ""
    }

    /// Refresh merge. Only an explicit status in `revokingStatuses` clears the signed token,
    /// entitlements and `validUntil`. A 2xx body with neither `status` nor `ok` says nothing about
    /// the license, so it keeps the token AND the current status (it never downgrades the record);
    /// every other status is stored as sent, keeping the token.
    static func merged(
        current: StoredLicense, body: LicenseServerResponse, refreshed: StoredLicense, revokingStatuses: Set<String>
    ) -> StoredLicense {
        let silent = body.status == nil && body.ok == nil
        let revoked = !silent && Set(revokingStatuses.map { $0.lowercased() }).contains(refreshed.status.lowercased())
        var value = current
        value.status = silent ? current.status : refreshed.status
        value.message = refreshed.message; value.lastRefreshedAt = refreshed.lastRefreshedAt
        if !revoked { value.validUntil = refreshed.validUntil ?? current.validUntil; value.entitlements = refreshed.entitlements ?? current.entitlements; value.signedToken = refreshed.signedToken ?? current.signedToken }
        else { value.validUntil = nil; value.entitlements = nil; value.signedToken = nil }
        value.activationToken = refreshed.activationToken ?? current.activationToken
        value.licenseId = refreshed.licenseId ?? current.licenseId
        value.licenseKind = refreshed.licenseKind ?? current.licenseKind; value.entitlementStage = refreshed.entitlementStage ?? current.entitlementStage
        value.licenseIssuedAt = refreshed.licenseIssuedAt ?? current.licenseIssuedAt; value.confirmationDueAt = refreshed.confirmationDueAt ?? current.confirmationDueAt
        return value
    }

    /// Builds the stored record for a signed lease envelope — the same builder ``activateLease(key:deviceLabel:)``
    /// and ``renewLease()`` use — for app bridge and lease flows that receive an envelope elsewhere.
    ///
    /// Fails closed, in this order: the envelope signature must verify against `publicKeyBase64url`
    /// (``LicenseLeaseEnvelope/verifySignature(publicKey:)``), then its `entitlementScope` must pass
    /// ``LicenseLeaseEnvelope/validateEntitlementScope(allowed:)``. Nothing is persisted.
    public static func license(
        fromLease lease: LicenseLeaseEnvelope, activationToken: String, deviceId: String,
        publicKeyBase64url: String, key: String? = nil, activatedAt: String? = nil,
        allowedScopes: Set<String> = LicenseEntitlementScope.mobileCompatible
    ) throws -> StoredLicense {
        guard let raw = Data(base64urlEncoded: publicKeyBase64url),
              let publicKey = try? Curve25519.Signing.PublicKey(rawRepresentation: raw)
        else { throw LicenseError.malformedPublicKey }
        try lease.verifySignature(publicKey: publicKey)
        try lease.validateEntitlementScope(allowed: allowedScopes)
        return license(from: lease, activationToken: activationToken, deviceId: deviceId, key: key, activatedAt: activatedAt)
    }

    private static func license(from lease: LicenseLeaseEnvelope, activationToken: String, deviceId: String, key: String? = nil, activatedAt: String? = nil) -> StoredLicense {
        StoredLicense(status: "active", deviceId: deviceId, key: key, activationToken: activationToken, validUntil: lease.expiresAt, activatedAt: activatedAt ?? ISO8601DateFormatter().string(from: Date()), lastRefreshedAt: ISO8601DateFormatter().string(from: Date()), signedToken: lease.entitlement, leaseId: lease.leaseId, leaseGeneration: lease.generation, leaseExpiresAtUnix: ISO8601DateFormatter().date(from: lease.expiresAt).map { Int64($0.timeIntervalSince1970) }, leaseGraceSeconds: lease.graceSeconds, entitlementScope: lease.entitlementScope)
    }
}

public extension LicenseActivationClient {
    /// DISPLAY ONLY. Reads the mutable cached status/`validUntil`; it is not proof of entitlement
    /// and must never gate a feature. Use ``StoredLicense/authorizedClaims(publicKeyBase64url:app:deviceId:now:)``.
    static func displayIsLicensed(_ license: StoredLicense?, graceDays: Int = 7, now: Date = Date()) -> Bool {
        guard let license, license.status == "active" else { return false }
        guard let validUntil = license.validUntil else { return true }
        guard let expiry = ISO8601DateFormatter().date(from: validUntil) else { return license.licenseKind != "trial" && license.entitlementStage != "provisional" }
        let exact = license.licenseKind == "trial" || license.entitlementStage == "provisional"
        return now < expiry.addingTimeInterval(Double(exact ? 0 : graceDays) * 86_400)
    }
}

public struct LicenseRequirement: Equatable, Sendable {
    public var tier: String?
    public var feature: String?
    public var allFeatures: [String]
    public var anyFeatures: [String]

    public init(tier: String? = nil, feature: String? = nil, allFeatures: [String] = [], anyFeatures: [String] = []) {
        self.tier = tier; self.feature = feature; self.allFeatures = allFeatures; self.anyFeatures = anyFeatures
    }

    public static var pro: Self { Self(tier: "pro") }
}

// MARK: Display-only raw helpers (cached, unsigned, mutable data: never authorization)

public func displayIsLicensed(_ license: StoredLicense?, graceDays: Int = 7, now: Date = Date()) -> Bool {
    LicenseActivationClient.displayIsLicensed(license, graceDays: graceDays, now: now)
}
public func displayTier(_ license: StoredLicense?) -> String? { license?.entitlements?.tier }
public func displayHasFeature(_ license: StoredLicense?, _ feature: String) -> Bool { license?.entitlements?.hasFeature(feature) == true }
public func displayIsPro(_ license: StoredLicense?, graceDays: Int = 7, now: Date = Date()) -> Bool {
    displayIsLicensed(license, graceDays: graceDays, now: now) && displayTier(license) == "pro"
}

// MARK: Authorization (derived only from signed, verified claims)

public extension StoredLicense {
    /// The only authorization source: a signed token that verifies against `publicKeyBase64url`
    /// and is bound to `app`, to this record's device (and to the live `deviceId` the caller must supply
    /// (the cached record device ID alone is never trusted), and to an unexpired `exp`. The record must also still be
    /// `active`; a missing, unsigned, forged, wrong-app, wrong-device or expired token yields nil.
    ///
    /// - Parameters:
    ///   - requireActiveStatus: default true, the strict gate (desktop `license.rs` requires
    ///     `status == "active"` too). False drops only the status check: a verifying token is
    ///     enough, as in ScrapeRight's original client. Signature, app, device and expiry still apply.
    ///   - acceptedTokenVersions: token `v` claims accepted; default `[2]`.
    func authorizedClaims(
        publicKeyBase64url: String, app: String, deviceId expectedDeviceId: String,
        now: Int = Int(Date().timeIntervalSince1970),
        requireActiveStatus: Bool = true,
        acceptedTokenVersions: Set<Int> = LicenseVerifier.defaultAcceptedVersions
    ) -> LicenseClaims? {
        if requireActiveStatus { guard status == "active" else { return nil } }
        guard !expectedDeviceId.isEmpty, expectedDeviceId == deviceId else { return nil }
        return verifiedClaims(publicKeyBase64url: publicKeyBase64url, app: app, now: now, acceptedTokenVersions: acceptedTokenVersions)
    }

    /// ``authorizedClaims(publicKeyBase64url:app:deviceId:now:requireActiveStatus:acceptedTokenVersions:)``
    /// with the key, app, live device id and knobs taken from `configuration`. Nil without a key.
    func authorizedClaims(
        configuration: LicenseClientConfiguration, now: Int = Int(Date().timeIntervalSince1970)
    ) -> LicenseClaims? {
        guard let key = configuration.publicKeyBase64url else { return nil }
        return authorizedClaims(
            publicKeyBase64url: key, app: configuration.app, deviceId: configuration.deviceID(), now: now,
            requireActiveStatus: configuration.requireActiveStatus, acceptedTokenVersions: configuration.acceptedTokenVersions
        )
    }
}

public extension LicenseClaims {
    /// Fail closed: an empty requirement, an unknown tier name, or a missing feature is denied.
    func satisfies(_ requirement: LicenseRequirement) -> Bool {
        if let requiredTier = requirement.tier {
            let rank: [String: Int] = ["free": 0, "plus": 1, "pro": 2]
            guard let actual = rank[tier], let needed = rank[requiredTier], actual >= needed else { return false }
        }
        if let feature = requirement.feature, !hasFeature(feature) { return false }
        if !requirement.allFeatures.allSatisfy({ hasFeature($0) }) { return false }
        if !requirement.anyFeatures.isEmpty && !requirement.anyFeatures.contains(where: { hasFeature($0) }) { return false }
        return requirement.tier != nil || requirement.feature != nil || !requirement.allFeatures.isEmpty || !requirement.anyFeatures.isEmpty
    }
}

public func isPro(
    _ license: StoredLicense?, publicKeyBase64url: String, app: String, deviceId: String, now: Int = Int(Date().timeIntervalSince1970),
    requireActiveStatus: Bool = true, acceptedTokenVersions: Set<Int> = LicenseVerifier.defaultAcceptedVersions
) -> Bool {
    license?.authorizedClaims(
        publicKeyBase64url: publicKeyBase64url, app: app, deviceId: deviceId, now: now,
        requireActiveStatus: requireActiveStatus, acceptedTokenVersions: acceptedTokenVersions
    )?.isPro == true
}

public func satisfiesRequirement(
    _ license: StoredLicense?, _ requirement: LicenseRequirement, publicKeyBase64url: String, app: String, deviceId: String,
    now: Int = Int(Date().timeIntervalSince1970),
    requireActiveStatus: Bool = true, acceptedTokenVersions: Set<Int> = LicenseVerifier.defaultAcceptedVersions
) -> Bool {
    license?.authorizedClaims(
        publicKeyBase64url: publicKeyBase64url, app: app, deviceId: deviceId, now: now,
        requireActiveStatus: requireActiveStatus, acceptedTokenVersions: acceptedTokenVersions
    )?.satisfies(requirement) == true
}

/// Small resolver seam apps can inject beside `RightKitPurchases.AccessResolver`.
public protocol LicenseEntitlementResolving: Sendable {
    func resolve() async -> LicenseClaims?
}

public struct StoredLicenseResolver: LicenseEntitlementResolving, Sendable {
    private let client: LicenseActivationClient
    private let publicKeyBase64url: String
    private let app: String
    private let now: @Sendable () -> Int

    public init(client: LicenseActivationClient, publicKeyBase64url: String, app: String, now: @escaping @Sendable () -> Int = { Int(Date().timeIntervalSince1970) }) {
        self.client = client; self.publicKeyBase64url = publicKeyBase64url; self.app = app; self.now = now
    }

    public func resolve() async -> LicenseClaims? {
        let license = await client.refreshedLicense()
        return license?.authorizedClaims(
            publicKeyBase64url: publicKeyBase64url, app: app, deviceId: client.configuration.deviceID(), now: now(),
            requireActiveStatus: client.configuration.requireActiveStatus,
            acceptedTokenVersions: client.configuration.acceptedTokenVersions
        )
    }
}

/// User-facing strings ``LicenseController`` sets. Defaults are RightKit's original strings; apps
/// override for tone or localisation. Errors still show their `localizedDescription`.
public struct LicenseMessages: Equatable, Sendable {
    /// After `activate`/`activateLease`, when the server sent no message (and `activatedPro` does not apply).
    public var activated = "License activated."
    /// When set, replaces the activation message whenever the new record verifies as Pro
    /// (e.g. ScrapeRight's "Pro entitlement restored."). Default nil: no Pro-specific message.
    public var activatedPro: String? = nil
    /// After a non-silent refresh, when the server sent no message (and `refreshedPro` does not apply).
    public var refreshed = "License refreshed."
    /// When set, replaces the refresh message whenever the refreshed record verifies as Pro.
    public var refreshedPro: String? = nil
    /// After `remove()`.
    public var removed = "License removed."
    /// When set, shown after a non-silent refresh whose lease renewal or legacy refresh got HTTP
    /// 404/410 (the server no longer knows this device). Default nil: the original message (the
    /// record's message or `refreshed` for a renewal, the error text for a legacy refresh).
    public var deviceRemoved: String? = nil
    /// When set (controllers with device state), a `remove()` whose local delete fails reports this
    /// prefix plus the error, lets the bridge be consumed again, queues nothing and keeps the
    /// license; the owed removal is queued only after the delete succeeded. Default nil: the
    /// removal is queued first and a failed local delete is ignored.
    public var removeFailedPrefix: String? = nil
    /// When set, `activate`/`activateLease` trim the key and answer a blank one with this text
    /// without a request. Default nil: the key is sent as given.
    public var emptyKey: String? = nil
    /// When set, `refresh` on a record with no activation token does nothing but (when not silent)
    /// show this text. Default nil: the refresh is attempted.
    public var noActivationToken: String? = nil
    /// Shown by `requestWindowsLinkCode` when no license is stored.
    public var linkNeedsLicense = "Activate a license on this device first."
    /// Shown by `requestWindowsLinkCode` when the stored license has no renewable lease.
    public var linkNeedsLease = "Reconnect on this device to create a renewable lease first."
    public init() {}
}

#if canImport(Combine)
/// Main-actor license state for app UI.
///
/// Every operation that reads or writes the store or publishes `license` (the initial load,
/// `activate`, `activateLease`, `persist`, `refresh`, `remove`, `retryPendingRemovals`) runs on
/// one serial chain: each starts only after the previous one finished, in call order. A call
/// therefore sees every earlier call's effects, and none of them can publish over it. In
/// particular, once `await remove()` returns, no earlier operation is still running and every
/// later one reads the already-emptied store, so no removed license is ever republished. Waiting
/// on the chain suspends; it never blocks the main actor.
@MainActor
public final class LicenseController: ObservableObject {
    @Published public private(set) var license: StoredLicense?
    @Published public private(set) var isBusy = false
    @Published public private(set) var message = ""

    public let client: LicenseActivationClient
    /// Strings this controller sets; see ``LicenseMessages``.
    public let messages: LicenseMessages
    /// Durable server-removal queue; nil for controllers built with `init(client:)`.
    public let pendingRemovals: PendingLicenseRemovalQueue?
    /// Bridge re-consumption gate; nil for controllers built with `init(client:)`.
    public let bridgeConsumption: BridgeConsumptionGate?
    /// Last operation on the serial chain; the next operation awaits it before it starts.
    private var operationTail: Task<Void, Never>?
    /// Advanced, synchronously at the call, by every operation that changes which license this
    /// device holds (`activate`, `activateLease`, `persist`, `remove`). A refresh remembers the value
    /// it started under and saves its answer only if it is unchanged: a refresh that raced one of
    /// those operations can never put the older record back.
    private(set) var mutationGeneration: UInt64 = 0
    /// The network half of the refresh in flight, so `remove()` can end the wait instead of queueing
    /// behind a slow server.
    private var inFlightRefresh: Task<LicenseRefreshResult, any Error>?

    public init(client: LicenseActivationClient, messages: LicenseMessages = LicenseMessages()) {
        self.client = client
        self.messages = messages
        self.pendingRemovals = nil
        self.bridgeConsumption = nil
        operationTail = Task { [weak self] in
            let loaded = await client.load()
            self?.license = loaded
        }
    }

    /// Controller with device-side removal housekeeping: `remove()` suppresses bridge consumption
    /// and queues the server removal durably before any network call, and queued removals are
    /// retried at init, after each successful refresh, and on `retryPendingRemovals()`.
    /// - Parameters:
    ///   - deviceState: device-only storage (never synced).
    ///   - namespace: key prefix; defaults to the client's app id.
    ///   - messages: user-facing strings; defaults are the original ones.
    ///   - bridgeState: separate storage for the bridge-consumption flag; nil uses `deviceState`.
    public init(
        client: LicenseActivationClient, deviceState: any LicenseDeviceStateStoring, namespace: String? = nil,
        messages: LicenseMessages = LicenseMessages(),
        bridgeState: (any LicenseDeviceStateStoring)? = nil
    ) {
        let scope = namespace ?? client.configuration.app
        self.client = client
        self.messages = messages
        self.pendingRemovals = PendingLicenseRemovalQueue(storage: deviceState, namespace: scope)
        self.bridgeConsumption = BridgeConsumptionGate(storage: bridgeState ?? deviceState, namespace: scope)
        operationTail = Task { [weak self] in
            let loaded = await client.load()
            guard let self else { return }
            self.license = loaded
            await self.deliverPendingRemovals()
        }
    }

    /// Runs `operation` after every operation enqueued before it, and returns its result. The
    /// operation runs in its own task, so a cancelled caller never leaves it half done.
    private func serialized<T: Sendable>(_ operation: @escaping @MainActor @Sendable () async -> T) async -> T {
        let previous = operationTail
        let task = Task { @MainActor in
            await previous?.value
            return await operation()
        }
        operationTail = Task { @MainActor in _ = await task.value }
        return await task.value
    }

    private func serializedThrowing<T: Sendable>(_ operation: @escaping @MainActor @Sendable () async throws -> T) async throws -> T {
        let previous = operationTail
        let task = Task { @MainActor in
            await previous?.value
            return try await operation()
        }
        operationTail = Task { @MainActor in _ = try? await task.value }
        return try await task.value
    }

    /// Waits until every operation enqueued so far has finished (tests).
    func waitForPendingOperations() async {
        while let tail = operationTail {
            await tail.value
            if operationTail == tail { return }
        }
    }

    /// See `BridgeConsumptionGate`. Always false for controllers built with `init(client:)`.
    public var isBridgeConsumptionSuppressed: Bool { bridgeConsumption?.isSuppressed ?? false }

    /// Pro from a verified signed token, restricted to `allowedEntitlementScopes`. ``isProCandidate``
    /// does not check scope, and lease renewal does not validate it, so this fails closed: no
    /// readable device id, or a disallowed scope on the record or in the signed claim, is not Pro.
    public var isProWithinAllowedScopes: Bool {
        let deviceId = client.configuration.deviceID()
        guard !deviceId.isEmpty, let license, let key = client.configuration.publicKeyBase64url,
              let claims = license.authorizedClaims(
                publicKeyBase64url: key, app: client.configuration.app, deviceId: deviceId,
                requireActiveStatus: client.configuration.requireActiveStatus,
                acceptedTokenVersions: client.configuration.acceptedTokenVersions
              ), claims.isPro else { return false }
        let allowed = client.configuration.allowedEntitlementScopes
        return (claims.scope.map(allowed.contains) ?? true)
            && (license.entitlementScope.map(allowed.contains) ?? true)
    }

    /// Not ``isProWithinAllowedScopes`` and no activation token to refresh or exchange with:
    /// only re-entering the key repairs the record.
    public var needsReconnectWithinAllowedScopes: Bool {
        guard let license, !isProWithinAllowedScopes else { return false }
        return license.activationToken?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ?? true
    }

    /// This device holds a record that is not Pro and has no activation token to recover with;
    /// only an explicit re-activation repairs it. See `StoredLicense.needsReconnect`.
    public var needsReconnect: Bool {
        guard let license else { return false }
        guard let key = client.configuration.publicKeyBase64url else {
            // Without a verification key nothing can be proven Pro: a token-less record is stuck.
            return license.activationToken?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ?? true
        }
        return license.needsReconnect(
            publicKeyBase64url: key, app: client.configuration.app, deviceId: client.configuration.deviceID(),
            requireActiveStatus: client.configuration.requireActiveStatus,
            acceptedTokenVersions: client.configuration.acceptedTokenVersions
        )
    }

    /// Delivers queued server removals. No-op for controllers built with `init(client:)`.
    @discardableResult
    public func retryPendingRemovals() async -> [PendingLicenseRemoval] {
        guard pendingRemovals != nil else { return [] }
        return await serialized { await self.deliverPendingRemovals() }
    }

    /// Unserialized delivery, for use inside an operation already on the chain.
    @discardableResult
    private func deliverPendingRemovals() async -> [PendingLicenseRemoval] {
        guard let pendingRemovals else { return [] }
        return await pendingRemovals.retry(using: client)
    }

    /// Activation through the renewable device-lease endpoint. Clears bridge suppression on
    /// success: an explicit activation is the user's way back after a removal.
    /// Nil when the key is blank and ``LicenseMessages/emptyKey`` says to refuse it.
    private func acceptedKey(_ key: String) -> String? {
        guard let refusal = messages.emptyKey else { return key }
        let trimmed = key.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty {
            message = refusal
            return nil
        }
        message = ""
        return trimmed
    }

    /// A code that links a Windows device to this device's lease; nil with ``message`` set on failure.
    public func requestWindowsLinkCode() async -> WindowsLinkCode? {
        guard let current = await client.load() else {
            message = messages.linkNeedsLicense
            return nil
        }
        guard current.leaseId?.isEmpty == false else {
            message = messages.linkNeedsLease
            return nil
        }
        isBusy = true; message = ""
        defer { isBusy = false }
        do { return try await client.requestWindowsLinkCode() } catch {
            message = error.localizedDescription
            return nil
        }
    }

    public func activateLease(_ key: String, deviceLabel: String? = nil) async {
        guard let sent = acceptedKey(key) else { return }
        mutationGeneration &+= 1
        await serialized {
            self.isBusy = true; defer { self.isBusy = false }
            do {
                self.license = try await self.client.activateLease(key: sent, deviceLabel: deviceLabel)
                self.bridgeConsumption?.allow()
                self.message = self.outcomeMessage(for: self.license, pro: self.messages.activatedPro, fallback: self.messages.activated)
            } catch { self.message = error.localizedDescription }
        }
    }

    /// Store an already-verified license obtained elsewhere (e.g. a continuity-bridge exchange
    /// the app performed) through the same device-only store as an activation. Does not clear
    /// bridge suppression.
    public func persist(_ verified: StoredLicense) async throws {
        mutationGeneration &+= 1
        try await serializedThrowing {
            try await self.client.store.save(verified)
            self.license = verified
        }
    }

    public var isProCandidate: Bool { verifiesPro(license) }

    public func activate(_ key: String) async {
        guard let sent = acceptedKey(key) else { return }
        mutationGeneration &+= 1
        await serialized {
            self.isBusy = true; defer { self.isBusy = false }
            do {
                self.license = try await self.client.activate(key: sent)
                self.bridgeConsumption?.allow()
                self.message = self.outcomeMessage(for: self.license, pro: self.messages.activatedPro, fallback: self.messages.activated)
            }
            catch { self.message = error.localizedDescription }
        }
    }

    /// Refreshes the stored record. A lease-bound record (`leaseId != nil`) renews through
    /// ``LicenseActivationClient/renewLease()``; any other record goes through
    /// ``LicenseActivationClient/refresh()``.
    ///
    /// - Parameter silent: for background refreshes (launch, foreground). Leaves `message` and
    ///   `isBusy` untouched (success or failure) and republishes `license` only when it changed.
    public func refresh(silent: Bool = false) async {
        if let refusal = messages.noActivationToken {
            guard await client.load()?.activationToken?.isEmpty == false else {
                if !silent { message = refusal }
                return
            }
            if !silent { message = "" }
        }
        await serialized { await self.performRefresh(silent: silent) }
    }

    private func performRefresh(silent: Bool) async {
        if !silent { isBusy = true }
        defer { if !silent { isBusy = false } }
        let generation = mutationGeneration
        do {
            // nil: a removal, activation or external write overtook this refresh. Its answer is
            // dropped whole (no publish, no message): the newer operation owns the outcome.
            guard let (fetched, removed) = try await routedRefresh(generation: generation) else { return }
            let refreshed = await stampDeviceRemoved(fetched, removed: removed)
            publish(refreshed, silent: silent)
            if !silent { message = refreshMessage(for: refreshed, deviceRemoved: removed) }
            // A completed round trip proves connectivity: flush owed removals now.
            await deliverPendingRemovals()
        } catch {
            guard generation == mutationGeneration else { return }
            if Self.isDeviceRemoved(error), let stamped = await stampDeviceRemoved(license, removed: true) { license = stamped }
            if !silent { message = failureMessage(for: error) }
        }
    }

    /// On a 404/410 the stored record's own `message` carries ``LicenseMessages/deviceRemoved`` too,
    /// so apps that render the record (not only the controller) show the removed-device text.
    private func stampDeviceRemoved(_ record: StoredLicense?, removed: Bool) async -> StoredLicense? {
        guard removed, let text = messages.deviceRemoved, var stamped = record, stamped.message != text else { return record }
        stamped.message = text
        try? await client.store.save(stamped)
        return stamped
    }

    private static func isDeviceRemoved(_ error: Error) -> Bool {
        if case let .serverStatus(status, _)? = error as? LicenseError { return status == 404 || status == 410 }
        return false
    }

    private func refreshMessage(for record: StoredLicense?, deviceRemoved: Bool) -> String {
        if deviceRemoved, let text = messages.deviceRemoved { return text }
        return outcomeMessage(for: record, pro: messages.refreshedPro, fallback: messages.refreshed)
    }

    private func failureMessage(for error: any Error) -> String {
        if let text = messages.deviceRemoved, case let .serverStatus(status, _)? = error as? LicenseError, status == 404 || status == 410 {
            return text
        }
        return error.localizedDescription
    }

    /// Removes the license from this device. With `init(client:)` this is the original
    /// best-effort deactivate. With device state configured, the order is: suppress bridge
    /// consumption, queue the owed server removal durably, delete the local record (Pro ends
    /// immediately, even offline), then attempt delivery; an undelivered removal stays queued.
    /// A record that could not be deleted stays in ``license``, and ``message`` says why.
    public func remove() async {
        // At the call, before queueing: the refresh in flight is superseded and its network wait
        // ends now, so removal does not sit behind a slow server and no refresh can undo it.
        mutationGeneration &+= 1
        inFlightRefresh?.cancel()
        await serialized { await self.performRemove() }
    }

    private func performRemove() async {
        isBusy = true; defer { isBusy = false }
        guard let pendingRemovals else {
            do { try await client.deactivate() } catch {
                message = error.localizedDescription
                return
            }
            license = nil
            message = messages.removed
            return
        }
        bridgeConsumption?.suppress()
        let current = await client.load()
        let owed = current.flatMap { PendingLicenseRemoval.owed(by: $0) }
        if let prefix = messages.removeFailedPrefix {
            do { try await client.store.remove() } catch {
                bridgeConsumption?.allow()
                message = prefix + error.localizedDescription
                return
            }
            license = nil
            message = messages.removed
            if let owed { await pendingRemovals.enqueue(owed) }
            await deliverPendingRemovals()
            return
        }
        if let owed { await pendingRemovals.enqueue(owed) }
        do {
            try await client.store.remove()
            license = nil
            message = messages.removed
        } catch {
            message = error.localizedDescription
        }
        await deliverPendingRemovals()
    }

    /// The refresh round trip plus compare-and-save. A lease-bound record renews, any other record
    /// refreshes (``LicenseActivationClient/fetchRefresh(for:)``). The network wait runs in a task
    /// of its own that `remove()` cancels. After the wait the answer is saved only if the
    /// generation is unchanged AND the stored record is still the one the refresh started from
    /// (so an external writer, such as another process, is not overwritten); otherwise returns nil.
    private func routedRefresh(generation: UInt64) async throws -> (StoredLicense?, deviceRemoved: Bool)? {
        guard let started = await client.load() else { return (nil, false) }
        let network = self.client
        let fetch = Task { try await network.fetchRefresh(for: started) }
        inFlightRefresh = fetch
        defer { inFlightRefresh = nil }
        let result = try await fetch.value
        guard generation == mutationGeneration, await client.load() == started else { return nil }
        if result.shouldPersist { try await client.store.save(result.license) }
        return (result.license, result.deviceRemoved)
    }

    private func publish(_ refreshed: StoredLicense?, silent: Bool) {
        if silent, refreshed == license { return }
        license = refreshed
    }

    private func verifiesPro(_ record: StoredLicense?) -> Bool {
        record?.authorizedClaims(configuration: client.configuration)?.isPro == true
    }

    /// `pro` (when set and the record verifies as Pro), else the server message, else `fallback` —
    /// with `pro == nil` this is exactly the original `record?.message ?? fallback`.
    private func outcomeMessage(for record: StoredLicense?, pro: String?, fallback: String) -> String {
        if let pro, verifiesPro(record) { return pro }
        return record?.message ?? fallback
    }
}
#endif

/// CodeRight's display-only token adapter. It stores only opaque signed token bytes and a stable
/// device id; callers still verify through `LicenseVerifier` before exposing claims.
public struct CodeRightLicenseTokenStore: Sendable {
    private let store: KeychainLicenseStore
    public init(service: String = "app.coderight.license") { store = KeychainLicenseStore(service: service, account: "license-token") }
    public func loadToken() async -> String? { (await store.load())?.signedToken }
    public func saveToken(_ token: String) async throws { try await store.save(StoredLicense(status: "active", deviceId: deviceID(), signedToken: token.trimmingCharacters(in: .whitespacesAndNewlines))) }
    public func clear() async throws { try await store.remove() }
    public func deviceID() -> String { store.deviceID() }
}

/// Device families a lease can be activated from, and the `platform` value the lease server accepts
/// for each (`KNOWN_PLATFORMS` in the licensing API's `device-policy.ts`: macos, windows, linux, ios,
/// ipados, android, watchos). RightKitSwift ships for iOS, iPadOS and macOS only; visionOS, tvOS
/// and watchOS have no accepted lease value and are not mapped.
enum LeasePlatform: Sendable, Equatable {
    case mac, pad, phone

    static func wireValue(_ family: LeasePlatform) -> String {
        switch family {
        case .mac: "macos"
        case .pad: "ipados"
        case .phone: "ios"
        }
    }
}
