#if canImport(Observation)
import Foundation
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif
import Observation
import RightKitCredentials
import RightKitHTTP
import RightKitLicense
#if canImport(AuthenticationServices)
import AuthenticationServices
#endif

/// What the Sign in with Apple sheet returned, before the token is known to be usable.
public struct AppleIdentityCredential: Sendable {
    public var identityToken: Data?

    public init(identityToken: Data?) { self.identityToken = identityToken }

    #if canImport(AuthenticationServices)
    public init?(_ authorization: ASAuthorization) {
        guard let credential = authorization.credential as? ASAuthorizationAppleIDCredential else { return nil }
        self.identityToken = credential.identityToken
    }
    #endif

    public var tokenString: String? { AppleIdentity(identityToken: identityToken)?.identityToken }
}

/// The session in the Keychain service an app names, read without any guard variable: an account
/// session never silently moves to memory. An unavailable store reads as signed out.
public struct ServiceAccountSessionKeychain: AccountSessionKeyStoring {
    public var service: String

    public init(service: String) { self.service = service }

    private func backing() throws -> AccountSessionKeychainStore {
        AccountSessionKeychainStore(store: try SecretsStore(namespace: service, environment: [:]))
    }

    public func read() -> StoredAccountSession? { (try? backing())?.read() }

    public func write(_ session: StoredAccountSession) throws { try backing().write(session) }

    public func clear() { (try? backing())?.clear() }
}

private struct BridgeHTTPTransport: HTTPTransport {
    let base: any ContinuityBridgeTransport

    func send(_ request: URLRequest) async throws -> (Data, HTTPURLResponse) {
        let (data, response) = try await base.send(request)
        guard let http = response as? HTTPURLResponse else { throw AccountSessionError.badResponse }
        return (data, http)
    }

    func stream(_ request: URLRequest) async throws -> (HTTPURLResponse, AsyncThrowingStream<Data, Error>) {
        throw URLError(.unsupportedURL)
    }
}

@MainActor
private final class AccountStatusRelay {
    weak var model: AccountSessionModel?
}

/// Observable account session over ``AccountSessionStore``.
@MainActor
@Observable
public final class AccountSessionModel {
    public private(set) var status: AccountSessionStatus = .signedOut

    @ObservationIgnored private let keyStore: any AccountSessionKeyStoring
    @ObservationIgnored private let session: AccountSessionStore
    @ObservationIgnored private let app: String
    @ObservationIgnored private let platform: @MainActor () async -> String
    @ObservationIgnored private let linkRefused: String

    /// `linkRefused` replaces an empty server refusal of a purchase link.
    public init(
        baseURL: URL,
        app: String,
        platform: @escaping @MainActor () async -> String = { await LicenseActivationClient.platform() },
        linkRefused: String,
        keyStore: any AccountSessionKeyStoring,
        transport: any ContinuityBridgeTransport,
        now: @escaping @Sendable () -> Date = { Date() }
    ) {
        let relay = AccountStatusRelay()
        self.app = app
        self.platform = platform
        self.linkRefused = linkRefused
        self.keyStore = keyStore
        session = AccountSessionStore(
            client: AccountSessionClient(
                baseURL: baseURL,
                http: HTTPClient(transport: BridgeHTTPTransport(base: transport))
            ),
            keyStore: keyStore,
            now: now,
            onChange: { status in Task { @MainActor in relay.model?.apply(status) } }
        )
        relay.model = self
        status = AccountSessionStatus(session: keyStore.read())
    }

    private func apply(_ next: AccountSessionStatus) { status = next }

    @discardableResult
    public func reloadLocalStatus() -> AccountSessionStatus {
        status = AccountSessionStatus(session: keyStore.read())
        return status
    }

    public func renewedStatus() async {
        await session.renew()
        reloadLocalStatus()
    }

    @discardableResult
    public func signInWithApple(identityToken: String) async throws -> AccountSessionStatus {
        try await session.signInWithApple(identityToken: identityToken)
        return reloadLocalStatus()
    }

    public func bearerToken() throws -> String {
        guard let stored = keyStore.read() else { throw AccountSessionError.notSignedIn }
        return stored.token
    }

    public func signOut() async {
        await session.signOut()
        reloadLocalStatus()
    }

    public func delete() async throws {
        defer { reloadLocalStatus() }
        try await session.deleteAccount()
    }

    public func linkStoreKit(signedTransaction: String, deviceId: String) async throws -> LinkedPurchase {
        defer { reloadLocalStatus() }
        do {
            return try await session.linkStoreKit(
                signedTransaction: signedTransaction, deviceId: deviceId,
                app: app, platform: await platform()
            )
        } catch AccountSessionError.serverRejected(let message) where message.isEmpty {
            throw AccountSessionError.serverRejected(linkRefused)
        }
    }
}
#endif
