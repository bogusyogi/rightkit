import Foundation

// Sans-IO FFI bridge contract between native Apple hosts and `rightkit-vault-provider-ffi`
// (which wraps `rightkit-vault-sync`). Swift performs only HTTPS transport, Keychain persistence,
// and UI state binding; all cryptography, signing, verification, SAS derivation, bundle opening,
// roster verification, checkpoint signing, and v2_log verification execute in Rust.

// MARK: - Opaque FFI Handles

public struct VaultPairingHandle: Hashable, Sendable {
    public let rawValue: UInt
    public init(rawValue: UInt) { self.rawValue = rawValue }
}

public struct VaultRecoveryHandle: Hashable, Sendable {
    public let rawValue: UInt
    public init(rawValue: UInt) { self.rawValue = rawValue }
}

public struct VaultSyncHandle: Hashable, Sendable {
    public let rawValue: UInt
    public init(rawValue: UInt) { self.rawValue = rawValue }
}

// MARK: - FFI Bridge Protocol

public protocol VaultSyncFFIBridge: Sendable {
    func checkABI() throws

    // Pairing (New Device Join)
    func pairJoinBegin(requestJSON: Data) throws -> (handle: VaultPairingHandle, responseJSON: Data)
    func pairJoinClose(_ handle: VaultPairingHandle)
    func pairJoinReceiveOffer(_ handle: VaultPairingHandle, offerJSON: Data) throws -> Data
    func pairJoinConfirmCode(_ handle: VaultPairingHandle, code: String) throws -> Data
    func pairJoinCountersign(_ handle: VaultPairingHandle, draftJSON: Data) throws -> Data
    func pairJoinFinish(_ handle: VaultPairingHandle, bundleJSON: Data) throws -> Data

    // Access Recovery
    func recoveryBegin(requestJSON: Data) throws -> (handle: VaultRecoveryHandle, responseJSON: Data)
    func recoveryClose(_ handle: VaultRecoveryHandle)
    func recoverySignProof(_ handle: VaultRecoveryHandle, challengeJSON: Data) throws -> Data
    func recoveryPrepareEnroll(_ handle: VaultRecoveryHandle, rootKey: Data, bundleJSON: Data) throws -> Data

    // Sync & Verified Revocation
    func syncSessionOpen(
        account: String,
        rootDevice: String?,
        signSeed: Data,
        encSeed: Data,
        snapshotJSON: String?
    ) throws -> VaultSyncHandle
    func syncSessionClose(_ handle: VaultSyncHandle)
    func syncSessionSnapshot(_ handle: VaultSyncHandle) throws -> Data
    func syncSignSessionChallenge(_ handle: VaultSyncHandle, challengeJSON: Data) throws -> Data
    func syncPullRequest(_ handle: VaultSyncHandle, limit: Int) throws -> Data
    func syncStagePull(_ handle: VaultSyncHandle, responseJSON: Data) throws -> Data
    func syncConfirmApply(_ handle: VaultSyncHandle, appliedOK: Bool) throws -> Data
    func syncPreparePush(_ handle: VaultSyncHandle, requestJSON: Data) throws -> Data
    func syncApplyPushResponse(_ handle: VaultSyncHandle, responseJSON: Data) throws -> Data
}

// MARK: - HTTP Transport Contract (HTTPS-only, No Redirects)

public struct VaultHTTPRequest: Equatable, Sendable {
    public let method: String
    public let path: String
    public let authorization: String?
    public let body: Data?

    public init(method: String, path: String, authorization: String? = nil, body: Data? = nil) {
        self.method = method
        self.path = path
        self.authorization = authorization
        self.body = body
    }
}

public struct VaultHTTPResponse: Equatable, Sendable {
    public let statusCode: Int
    public let body: Data

    public init(statusCode: Int, body: Data) {
        self.statusCode = statusCode
        self.body = body
    }
}

public protocol VaultHTTPTransport: Sendable {
    func send(_ request: VaultHTTPRequest, origin: String) async throws -> VaultHTTPResponse
}

/// Validates that `origin` is a strict `https://host[:port]` origin with no path, query, fragment, or userinfo.
public enum VaultOriginPolicy {
    public static func validatedOrigin(_ raw: String) throws -> String {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.hasPrefix("https://"),
              !trimmed.hasSuffix("/"),
              let components = URLComponents(string: trimmed),
              components.scheme == "https",
              let host = components.host, !host.isEmpty,
              components.user == nil,
              components.password == nil,
              components.path.isEmpty,
              components.query == nil,
              components.fragment == nil
        else {
            throw ProviderError.refused("sync server origin must be an https:// origin")
        }
        return trimmed
    }

    public static func requestURL(origin: String, path: String) throws -> URL {
        let base = try validatedOrigin(origin)
        guard path.hasPrefix("/"), !path.hasPrefix("//"),
              let url = URL(string: base + path)
        else {
            throw ProviderError.refused("invalid sync request path")
        }
        return url
    }
}

/// Default `URLSession` transport: strict HTTPS origin, no HTTP redirects, bounded response size.
public final class URLSessionVaultHTTPTransport: VaultHTTPTransport, @unchecked Sendable {
    private static let maxResponseBytes = 8 * 1024 * 1024
    private let session: URLSession

    public init(configuration: URLSessionConfiguration = .ephemeral) {
        let delegate = NoRedirectDelegate()
        self.session = URLSession(configuration: configuration, delegate: delegate, delegateQueue: nil)
    }

    public func send(_ request: VaultHTTPRequest, origin: String) async throws -> VaultHTTPResponse {
        let url = try VaultOriginPolicy.requestURL(origin: origin, path: request.path)
        var urlRequest = URLRequest(url: url)
        urlRequest.httpMethod = request.method
        urlRequest.timeoutInterval = 30
        if let authorization = request.authorization {
            urlRequest.setValue(authorization, forHTTPHeaderField: "Authorization")
        }
        if let body = request.body {
            urlRequest.httpBody = body
            urlRequest.setValue("application/json", forHTTPHeaderField: "Content-Type")
        }
        urlRequest.setValue("application/json", forHTTPHeaderField: "Accept")
        let (data, response) = try await session.data(for: urlRequest)
        guard let http = response as? HTTPURLResponse else {
            throw ProviderError.unavailable
        }
        guard data.count <= Self.maxResponseBytes else {
            throw ProviderError.refused("sync response exceeded maximum allowed size")
        }
        return VaultHTTPResponse(statusCode: http.statusCode, body: data)
    }
}

private final class NoRedirectDelegate: NSObject, URLSessionTaskDelegate, Sendable {
    func urlSession(
        _ session: URLSession,
        task: URLSessionTask,
        willPerformHTTPRedirection response: HTTPURLResponse,
        newRequest request: URLRequest,
        completionHandler: @escaping (URLRequest?) -> Void
    ) {
        completionHandler(nil)
    }
}

// MARK: - Device Key & Sync State Persistence

public struct VaultPersistedDeviceState: Sendable {
    public let account: String
    public let deviceID: String
    public let rootDevice: String
    public let signSeed: Data
    /// Empty once the vault keeps it, sealed under the root key.
    public let encSeed: Data
    public let syncSnapshotJSON: String

    public init(
        account: String,
        deviceID: String,
        rootDevice: String,
        signSeed: Data,
        encSeed: Data,
        syncSnapshotJSON: String
    ) {
        self.account = account
        self.deviceID = deviceID
        self.rootDevice = rootDevice
        self.signSeed = signSeed
        self.encSeed = encSeed
        self.syncSnapshotJSON = syncSnapshotJSON
    }
}

/// Persists the device's Ed25519 signing seed, X25519 encryption seed, and Rust `SyncClient`
/// rollback-protection snapshot (e.g. Keychain + App Group store).
public protocol VaultDeviceKeyPersistence: Sendable {
    func saveDeviceState(_ state: VaultPersistedDeviceState) throws
    func loadDeviceState(account: String) throws -> VaultPersistedDeviceState?
    func updateSyncSnapshot(account: String, snapshotJSON: String) throws
    /// Removes the signing seed kept apart too.
    func clearDeviceState(account: String) throws
    /// The signing seed, kept apart from the rest: it signs in before the person is verified, and reading it must not read
    /// `encSeed`, which opens what is downloaded. nil when it was not stored; then nothing is downloaded early.
    func loadSigningSeed(account: String) throws -> Data?
    func saveSigningSeed(account: String, signSeed: Data) throws
}

public extension VaultDeviceKeyPersistence {
    func loadSigningSeed(account: String) throws -> Data? { nil }
    func saveSigningSeed(account: String, signSeed: Data) throws {}
}

/// The request of `preparePhoneSync` and `phoneChange`: who signs in, and from which state it goes on.
enum VaultEarlyRequest {
    static func make(vaultURL: URL, account: String, origin: String,
                     deviceKeys: any VaultDeviceKeyPersistence) -> VaultOneUseRequest? {
        guard var seed = try? deviceKeys.loadSigningSeed(account: account) else { return nil }
        defer { VaultSensitiveBytes.zeroize(&seed) }
        return try? VaultOneUseRequest(fields: [
            "state_path": vaultURL.appendingPathExtension("sync").path,
            "account": account,
            "origin": origin,
            "sign_seed_b64": seed.base64EncodedString(),
        ])
    }
}

// MARK: - Shared Buffer Zeroization Helper

enum VaultSensitiveBytes {
    /// Copies `source` into a uniquely owned `Data` buffer so `resetBytes` zeroes it without CoW aliasing.
    static func copyOwned(_ source: Data) -> Data {
        source.withUnsafeBytes { Data($0) }
    }

    static func zeroize(_ data: inout Data) {
        guard !data.isEmpty else { return }
        data.resetBytes(in: 0..<data.count)
        data = Data()
    }

    static func zeroizeOptional(_ data: inout Data?) {
        if let count = data?.count, count > 0 {
            data?.resetBytes(in: 0..<count)
        }
        data = nil
    }
}

/// A request that holds a password. One owner, so what is cleared after its use is the buffer that was sent and not a
/// copy of it. Used once.
final class VaultOneUseRequest: @unchecked Sendable {
    private var bytes: Data

    init(_ request: Data) {
        bytes = VaultSensitiveBytes.copyOwned(request)
    }

    init(fields: [String: Any]) throws {
        // Nobody else holds this buffer, so the zeroes go into it and not into a copy.
        var made = try JSONSerialization.data(withJSONObject: fields)
        bytes = VaultSensitiveBytes.copyOwned(made)
        VaultSensitiveBytes.zeroize(&made)
    }

    deinit { bytes.resetBytes(in: 0..<bytes.count) }

    func use<Answer>(_ send: (Data) throws -> Answer) rethrows -> Answer {
        defer { bytes.resetBytes(in: 0..<bytes.count) }
        return try send(bytes)
    }

    func withBytes<Answer>(_ look: (UnsafeRawBufferPointer) -> Answer) -> Answer { bytes.withUnsafeBytes(look) }
}

// MARK: - Worker Error Code Extraction

enum VaultWorkerErrorParser {
    static func errorCode(from body: Data) -> String? {
        guard let obj = try? JSONSerialization.jsonObject(with: body) as? [String: Any],
              let err = obj["error"] as? [String: Any],
              let code = err["code"] as? String
        else { return nil }
        return code
    }
}
