// GitHub device-code sign-in over RightKitOAuth.
#if os(iOS) || os(macOS)
import Foundation
import RightKitOAuth

public struct GitHubOAuthCredential: Codable, Sendable {
    public let accessToken: String
    public let refreshToken: String?
    public let expiresAt: Date?
    public let refreshExpiresAt: Date?
}

public enum GitHubAuthError: LocalizedError, Equatable, Sendable {
    case reconnectRequired

    public var errorDescription: String? {
        "GitHub access was revoked or has expired. Reconnect GitHub to continue."
    }
}

@MainActor
final class GitHubOAuth {
    init() {}

    /// The system presenter of the device page exists only where UIKit does; a Mac connects with a token.
    func signIn(clientID: String) async throws -> GitHubOAuthCredential {
        #if canImport(UIKit)
        do {
            let client = try DeviceCodeClient(config: .github(clientID: Self.trimmed(clientID)))
            return Self.credential(from: try await client.signIn(presenter: SystemDeviceCodePresenter()))
        } catch {
            throw Self.mapped(error)
        }
        #else
        throw GitHubOAuthFailure("GitHub login in the browser is not available on this Mac. Connect with a token.")
        #endif
    }

    func refresh(clientID: String, refreshToken: String) async throws -> GitHubOAuthCredential {
        do {
            let client = try DeviceCodeClient(config: .github(clientID: Self.trimmed(clientID)))
            return Self.credential(from: try await client.refresh(refreshToken: refreshToken))
        } catch OAuthError.needsReauth {
            throw GitHubAuthError.reconnectRequired
        } catch let OAuthError.provider(_, code, _) where Self.deadGrantCodes.contains(code) {
            throw GitHubAuthError.reconnectRequired
        } catch {
            throw Self.mapped(error)
        }
    }

    private static let deadGrantCodes: Set<String> = [
        "bad_refresh_token", "bad_verification_code", "refresh_token_expired",
        "invalid_grant", "unauthorized_client"
    ]

    private static func trimmed(_ value: String) -> String {
        value.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private static func credential(from value: DeviceCredential) -> GitHubOAuthCredential {
        GitHubOAuthCredential(
            accessToken: value.tokens.accessToken,
            refreshToken: value.tokens.refreshToken,
            expiresAt: value.expiresAt,
            refreshExpiresAt: value.refreshExpiresAt
        )
    }

    private static func mapped(_ error: Error) -> Error {
        guard let error = error as? OAuthError else { return error }
        switch error {
        case .deviceCodeExpired:
            return GitHubOAuthFailure("GitHub login code expired. Try again.")
        case .accessDenied:
            return GitHubOAuthFailure("GitHub login was cancelled.")
        case .deviceFlowDisabled:
            return GitHubOAuthFailure("GitHub App device login is disabled.")
        case .invalidConfig(let reason):
            return GitHubOAuthFailure(
                reason == "could not open the sign-in page"
                    ? "Could not open GitHub login."
                    : "GitHub App login is not configured in this build."
            )
        case .cancelled:
            return CancellationError()
        case .provider(_, let code, let description):
            return GitHubOAuthFailure(
                code == "invalid_device_authorization"
                    ? "GitHub returned an invalid device authorization."
                    : (description ?? code)
            )
        case .callback:
            return GitHubOAuthFailure("GitHub returned no access token.")
        case .http(let failure):
            return GitHubOAuthFailure("GitHub login failed: \(failure.description)")
        case .needsReauth:
            return GitHubAuthError.reconnectRequired
        default:
            return GitHubOAuthFailure("GitHub login failed.")
        }
    }
}

private struct GitHubOAuthFailure: LocalizedError {
    let value: String
    init(_ value: String) { self.value = value }
    var errorDescription: String? { value }
}
#endif
