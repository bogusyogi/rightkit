import Foundation
import Security

/// Keychain account names of an app's synced credentials. The raw values are stored item names.
public enum SuiteCredentialAccount: Hashable, Sendable {
    /// Versioned account-scoped Apple-sync opt-in marker. Not a credential.
    case syncConsent
    /// Opaque Pro continuity token. Not an entitlement.
    case proBridge
    /// The user's own API key for a provider.
    case providerAPIKey(String)

    public var rawValue: String {
        switch self {
        case .syncConsent: "sync.consent"
        case .proBridge: "pro.bridge"
        case let .providerAPIKey(provider): "api.\(provider.lowercased())"
        }
    }

    /// The credentials the Apple-device sync switch moves: the Pro token and every provider key.
    public static func syncable(providers: [String]) -> [SuiteCredentialAccount] {
        [.proBridge] + providers.map { .providerAPIKey($0) }
    }
}

/// A Keychain status as an error. `fallback` is the app's sentence for a status the system has no text for.
public struct KeychainStatusError: LocalizedError, Sendable {
    public let status: OSStatus
    public let fallback: String

    public init(_ status: OSStatus, fallback: String) {
        self.status = status
        self.fallback = fallback
    }

    public var errorDescription: String? {
        SecCopyErrorMessageString(status, nil) as String? ?? fallback
    }
}
