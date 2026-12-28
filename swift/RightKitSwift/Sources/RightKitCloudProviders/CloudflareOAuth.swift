// Cloudflare OAuth (authorization code with PKCE). The host supplies the redirect, client id and log subsystem.
#if os(iOS) || os(macOS)
import Foundation
import os
import RightKitOAuth

public struct CloudflareOAuthCredential: Codable, Sendable, Equatable {
    public let accessToken: String
    public let refreshToken: String
    public let expiresAt: Date
    public let scopes: [String]

    public init(accessToken: String, refreshToken: String, expiresAt: Date, scopes: [String]) {
        self.accessToken = accessToken
        self.refreshToken = refreshToken
        self.expiresAt = expiresAt
        self.scopes = scopes
    }
}

public protocol CloudflareOAuthClientProtocol: Sendable {
    func authorize() async throws -> CloudflareOAuthCredential
    func refresh(_ credential: CloudflareOAuthCredential) async throws -> CloudflareOAuthCredential
    func revoke(_ credential: CloudflareOAuthCredential) async
}

public struct CloudflareOAuth: CloudflareOAuthClientProtocol {
    private static let authorizeURL = URL(string: "https://dash.cloudflare.com/oauth2/auth")!
    private static let tokenURL = URL(string: "https://dash.cloudflare.com/oauth2/token")!
    private static let revokeURL = URL(string: "https://dash.cloudflare.com/oauth2/revoke")!

    /// Dot-delimited default scopes matching Cloudflare's OAuth scope registry (`GET /client/v4/oauth/scopes`).
    /// Includes `page.write` so CodeRight callers that omit `scopes` keep Pages access.
    public static let defaultScopes: [String] = [
        "account-settings.read",
        "memberships.read",
        "workers-scripts.write",
        "page.write",
        "d1.write",
        "workers-r2.write",
        "offline_access",
    ]

    /// Minimal dot-delimited scopes required for Ward single-owner sync setup (no Pages scope).
    public static let wardSyncSetupScopes: [String] = [
        "account-settings.read",
        "memberships.read",
        "workers-scripts.write",
        "d1.write",
        "workers-r2.write",
        "offline_access",
    ]

    private let runner: any WebAuthRunning
    private let redirectURI: URL
    private let scopes: [String]
    private let log: Logger
    private let configuredClientID: @Sendable () -> String

    public init(
        redirectURI: URL,
        logSubsystem: String,
        scopes: [String] = Self.defaultScopes,
        clientID: @escaping @Sendable () -> String,
        runner: any WebAuthRunning = SystemWebAuthRunner()
    ) {
        self.redirectURI = redirectURI
        self.scopes = scopes
        self.log = Logger(subsystem: logSubsystem, category: "cloudflare-oauth")
        self.configuredClientID = clientID
        self.runner = runner
    }

    public func authorize() async throws -> CloudflareOAuthCredential {
        let signIn = OAuthSignIn(client: try client(), runner: runner)
        do {
            return try Self.credential(from: try await signIn.signIn(prefersEphemeralSession: true), fallbackScopes: scopes)
        } catch let error as OAuthError {
            throw Self.failure(error)
        }
    }

    public func refresh(_ credential: CloudflareOAuthCredential) async throws -> CloudflareOAuthCredential {
        let current = TokenSet(
            accessToken: credential.accessToken,
            refreshToken: credential.refreshToken,
            scope: credential.scopes.joined(separator: " ")
        )
        do {
            return try Self.credential(from: try await client().refresh(current), fallbackScopes: scopes)
        } catch let error as OAuthError {
            throw Self.failure(error)
        }
    }

    public func revoke(_ credential: CloudflareOAuthCredential) async {
        do {
            try await client().revoke(credential.refreshToken, hint: .refreshToken)
        } catch {
            let kind = String(describing: type(of: error))
            log.error("Cloudflare token revocation failed; the local disconnect went ahead: \(kind, privacy: .public)")
        }
    }

    func client() throws -> OAuthClient {
        let config = OAuthConfig(
            authorizationURL: Self.authorizeURL,
            tokenURL: Self.tokenURL,
            clientID: try Self.validClientID(configuredClientID()),
            redirectURI: redirectURI,
            scopes: scopes,
            revocationURL: Self.revokeURL
        )
        do {
            return try OAuthClient(config: config)
        } catch let error as OAuthError {
            throw Self.failure(error)
        }
    }

    static func credential(from tokens: TokenSet, fallbackScopes: [String] = defaultScopes) throws -> CloudflareOAuthCredential {
        guard !tokens.accessToken.isEmpty else {
            throw CloudflareOAuthFailure.message("Cloudflare returned no access token.")
        }
        guard let refreshToken = tokens.refreshToken, !refreshToken.isEmpty else {
            throw CloudflareOAuthFailure.message("Cloudflare returned no refresh token.")
        }
        let granted = (tokens.scope ?? fallbackScopes.joined(separator: " "))
            .split(separator: " ")
            .map(String.init)
        return CloudflareOAuthCredential(
            accessToken: tokens.accessToken,
            refreshToken: refreshToken,
            expiresAt: tokens.obtainedAt.addingTimeInterval(tokens.expiresIn ?? 0),
            scopes: granted
        )
    }

    static func failure(_ error: OAuthError) -> CloudflareOAuthFailure {
        switch error {
        case .cancelled:
            return .canceled("Cloudflare login was cancelled.")
        case let .provider(_, code, description):
            return .message((description ?? code).replacingOccurrences(of: "+", with: " "))
        case .needsReauth:
            return .message("Cloudflare sign-in expired. Sign in again.")
        case let .callback(detail):
            return .message("Cloudflare login response was rejected: \(detail).")
        case let .invalidConfig(detail):
            return .message("Cloudflare login is misconfigured: \(detail).")
        default:
            return .message("Cloudflare login failed: \(error).")
        }
    }

    static func validClientID(_ value: String) throws -> String {
        let value = value.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !value.isEmpty, !value.contains("$(") else {
            throw CloudflareOAuthFailure.message("Cloudflare login is not configured in this build.")
        }
        return value
    }
}

enum CloudflareOAuthFailure: LocalizedError, Equatable {
    case message(String)
    case canceled(String)

    var errorDescription: String? {
        switch self {
        case let .message(value), let .canceled(value):
            return value
        }
    }
}
#endif
