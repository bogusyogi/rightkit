// Cloudflare account connector. The host names the preference prefix, secret store and OAuth client.
#if os(iOS) || os(macOS)
import Foundation
import Observation
import RightKitCredentials

public struct LocalRuntimeCloudflareConfiguration: Encodable, Sendable {
    public let apiToken: String
    public let accountId: String
}

public struct LocalCloudflareTunnelConfiguration: Encodable, Sendable {
    public let apiToken: String
    public let accountId: String
    public let publicHostname: String
}

public struct CloudflareResourceSummary: Sendable, Equatable {
    public var pages: [String] = []
    public var buckets: [String] = []
    public var workers: [String] = []
}

public struct CloudflareAccount: Decodable, Sendable, Equatable, Identifiable {
    public let id: String
    public let name: String
}

@MainActor
@Observable
public final class CloudflareAccountStore {
    /// Signs in, runs `signedIn`, then lists the account's resources.
    public func signIn(gate: AppLockGate, signedIn: @MainActor () -> Void) async throws {
        try await signIn()
        signedIn()
        await loadResources(gate: gate)
    }

    /// Makes `id` the active account and lists its resources.
    public func switchAccount(id: String, gate: AppLockGate) {
        selectAccount(id: id)
        Task { await loadResources(gate: gate) }
    }

    public func reloadIfConnected(gate: AppLockGate) async {
        guard isConnected else { return }
        await loadResources(gate: gate)
    }

    private var connectedKey: String { defaultsPrefix + "connected" }
    private var accountIdKey: String { defaultsPrefix + "account-id" }
    private var accountNameKey: String { defaultsPrefix + "account-name" }
    private static let refreshTokenSecretId = "cloudflare.com.refresh"
    private static let accessTokenSecretId = "cloudflare.com.access"
    private static let refreshThreshold: TimeInterval = 120

    public private(set) var isConnected: Bool
    public private(set) var accountID: String?
    public private(set) var accountName: String?
    public private(set) var resources = CloudflareResourceSummary()
    public private(set) var isLoading = false
    public private(set) var lastError: String?
    public private(set) var availableAccounts: [CloudflareAccount] = []

    private let defaultsPrefix: String
    private let defaults: UserDefaults
    private let secrets: SecretStore
    private let oauthClient: any CloudflareOAuthClientProtocol
    private var credential: CloudflareOAuthCredential?

    public init(
        defaultsPrefix: String,
        secrets: SecretStore,
        oauthClient: any CloudflareOAuthClientProtocol,
        defaults: UserDefaults = .standard
    ) {
        self.defaultsPrefix = defaultsPrefix
        self.defaults = defaults
        self.secrets = secrets
        self.oauthClient = oauthClient
        isConnected = defaults.bool(forKey: defaultsPrefix + "connected")
        accountID = defaults.string(forKey: defaultsPrefix + "account-id")
        accountName = defaults.string(forKey: defaultsPrefix + "account-name")
        credential = Self.loadCredential(secrets: secrets, defaults: defaults, expiresAtKey: defaultsPrefix + "expires-at")
    }

    public func signIn() async throws {
        let newCredential = try await oauthClient.authorize()
        try persist(credential: newCredential)
        credential = newCredential
        let accounts: [CloudflareAccount] = try await request(
            path: "accounts?per_page=50", token: newCredential.accessToken
        )
        availableAccounts = accounts
        lastError = nil
        guard let first = accounts.first else {
            throw CloudflareFailure("Cloudflare returned no accessible account.")
        }
        if accountID == nil {
            selectAccount(id: first.id)
        }
    }

    public func selectAccount(id: String) {
        let trimmed = id.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        let match = availableAccounts.first(where: { $0.id == trimmed })
        accountID = trimmed
        accountName = match?.name ?? accountName
        isConnected = true
        defaults.set(true, forKey: connectedKey)
        defaults.set(trimmed, forKey: accountIdKey)
        if let name = match?.name {
            defaults.set(name, forKey: accountNameKey)
        }
    }

    /// Stays connected, with ``lastError`` set, when a token could not be deleted.
    public func disconnect() {
        do {
            try secrets.remove(kind: .toolAPIKey, id: Self.refreshTokenSecretId)
            try secrets.remove(kind: .toolAPIKey, id: Self.accessTokenSecretId)
        } catch {
            lastError = (error as? LocalizedError)?.errorDescription ?? error.localizedDescription
            return
        }
        lastError = nil
        if let credential {
            Task { await oauthClient.revoke(credential) }
        }
        credential = nil
        isConnected = false
        accountID = nil
        accountName = nil
        availableAccounts = []
        resources = .init()
        defaults.removeObject(forKey: connectedKey)
        defaults.removeObject(forKey: accountIdKey)
        defaults.removeObject(forKey: accountNameKey)
        defaults.removeObject(forKey: defaultsPrefix + "expires-at")
    }

    public func configuration(gate: AppLockGate) async throws -> LocalRuntimeCloudflareConfiguration {
        try await gate.unlockIfNeeded(reason: "Use Cloudflare to deploy this workspace.")
        guard var current = credential ?? Self.loadCredential(secrets: secrets, defaults: defaults, expiresAtKey: defaultsPrefix + "expires-at") else {
            throw CloudflareFailure("Cloudflare credential is missing. Connect Cloudflare again.")
        }
        if current.expiresAt.timeIntervalSinceNow < Self.refreshThreshold {
            current = try await oauthClient.refresh(current)
            try persist(credential: current)
        }
        credential = current
        guard let accountID, !accountID.isEmpty else {
            throw CloudflareFailure("Cloudflare credential is missing. Connect Cloudflare again.")
        }
        return .init(apiToken: current.accessToken, accountId: accountID)
    }

    public func tunnelConfiguration(
        gate: AppLockGate,
        publicHostname: String
    ) async throws -> LocalCloudflareTunnelConfiguration {
        let hostname = publicHostname.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !hostname.isEmpty,
              !hostname.contains("://"),
              !hostname.contains("/"),
              !hostname.contains(where: { $0.isWhitespace })
        else {
            throw CloudflareFailure("Enter an already managed Cloudflare DNS hostname.")
        }
        let configuration = try await configuration(gate: gate)
        return .init(
            apiToken: configuration.apiToken,
            accountId: configuration.accountId,
            publicHostname: hostname
        )
    }

    public func loadResources(gate: AppLockGate) async {
        isLoading = true
        defer { isLoading = false }
        do {
            let config = try await configuration(gate: gate)
            async let pages: [CloudflarePage] = request(
                path: "accounts/\(config.accountId)/pages/projects", token: config.apiToken
            )
            async let buckets: CloudflareBuckets = request(
                path: "accounts/\(config.accountId)/r2/buckets", token: config.apiToken
            )
            async let workers: [CloudflareWorker] = request(
                path: "accounts/\(config.accountId)/workers/scripts", token: config.apiToken
            )
            let values = try await (pages, buckets, workers)
            resources = .init(
                pages: values.0.map(\.name).sorted(),
                buckets: values.1.buckets.map(\.name).sorted(),
                workers: values.2.compactMap(\.id).sorted()
            )
            lastError = nil
        } catch {
            lastError = (error as? LocalizedError)?.errorDescription ?? error.localizedDescription
        }
    }

    private func persist(credential: CloudflareOAuthCredential) throws {
        try secrets.store(credential.refreshToken, kind: .toolAPIKey, id: Self.refreshTokenSecretId)
        try secrets.store(credential.accessToken, kind: .toolAPIKey, id: Self.accessTokenSecretId)
        defaults.set(credential.expiresAt.timeIntervalSince1970, forKey: defaultsPrefix + "expires-at")
    }

    private static func loadCredential(
        secrets: SecretStore,
        defaults: UserDefaults,
        expiresAtKey: String
    ) -> CloudflareOAuthCredential? {
        guard let access = (try? secrets.read(kind: .toolAPIKey, id: accessTokenSecretId)) ?? nil,
              let refresh = (try? secrets.read(kind: .toolAPIKey, id: refreshTokenSecretId)) ?? nil
        else { return nil }
        let stored = defaults.object(forKey: expiresAtKey) as? Double
        return CloudflareOAuthCredential(
            accessToken: access,
            refreshToken: refresh,
            expiresAt: stored.map { Date(timeIntervalSince1970: $0) } ?? .distantPast,
            scopes: []
        )
    }

    private func request<T: Decodable>(path: String, token: String) async throws -> T {
        guard let url = URL(string: "https://api.cloudflare.com/client/v4/\(path)") else {
            throw CloudflareFailure("Invalid Cloudflare request.")
        }
        var urlRequest = URLRequest(url: url)
        urlRequest.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        urlRequest.setValue("application/json", forHTTPHeaderField: "Accept")
        urlRequest.timeoutInterval = 15

        let session = URLSession(
            configuration: .ephemeral,
            delegate: NoRedirectSessionDelegate.shared,
            delegateQueue: nil
        )
        let (data, response) = try await session.data(for: urlRequest)
        let body = Data(data.prefix(512 * 1024))

        guard let http = response as? HTTPURLResponse else {
            throw CloudflareFailure("Cloudflare returned an invalid response.")
        }
        guard (200..<300).contains(http.statusCode) else {
            if let message = Self.errorMessage(from: body) {
                throw CloudflareFailure(message)
            }
            throw CloudflareFailure("Cloudflare returned HTTP \(http.statusCode).")
        }
        let envelope = try JSONDecoder().decode(CloudflareEnvelope<T>.self, from: body)
        guard envelope.success else {
            throw CloudflareFailure(Self.errorMessage(from: body) ?? "Cloudflare rejected this request.")
        }
        return envelope.result
    }

    private static func errorMessage(from body: Data) -> String? {
        guard let decoded = try? JSONDecoder().decode(CloudflareErrorEnvelope.self, from: body),
              let first = decoded.errors?.first
        else { return nil }
        return first.message
    }
}

/// One screen's sign-in: whether it is running and why the last one failed.
@MainActor
@Observable
public final class CloudflareSignInModel {
    public private(set) var isSigningIn = false
    public private(set) var error: String?

    public init() {}

    public func signIn(_ store: CloudflareAccountStore, gate: AppLockGate) async {
        isSigningIn = true
        defer { isSigningIn = false }
        do {
            try await store.signIn(gate: gate) { error = nil }
        } catch {
            self.error = error.localizedDescription
        }
    }
}

private final class NoRedirectSessionDelegate: NSObject, URLSessionTaskDelegate {
    static let shared = NoRedirectSessionDelegate()

    func urlSession(
        _ session: URLSession,
        task: URLSessionTask,
        willPerformHTTPRedirection response: HTTPURLResponse,
        newRequest request: URLRequest
    ) async -> URLRequest? {
        nil
    }
}

private struct CloudflareEnvelope<T: Decodable>: Decodable {
    let success: Bool
    let result: T
}

private struct CloudflareErrorEnvelope: Decodable {
    struct CloudflareAPIError: Decodable { let message: String }
    let errors: [CloudflareAPIError]?
}

private struct CloudflarePage: Decodable { let name: String }
private struct CloudflareBucket: Decodable { let name: String }
private struct CloudflareBuckets: Decodable { let buckets: [CloudflareBucket] }
private struct CloudflareWorker: Decodable { let id: String? }

struct CloudflareFailure: LocalizedError {
    let message: String
    init(_ message: String) { self.message = message }
    var errorDescription: String? { message }
}

extension CloudflareSignInModel {
    /// A failed sign-in first, then the account's last failure.
    public func notice(_ store: CloudflareAccountStore) -> String? { error ?? store.lastError }
}
#endif
