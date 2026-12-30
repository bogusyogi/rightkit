#if canImport(AuthenticationServices) && !os(watchOS)
import AuthenticationServices
import Foundation

// `IdentityStoreClient` over the system's `ASCredentialIdentityStore`: the cache AutoFill reads to decide what to suggest
// (QuickType suggestions, the passkey sheet) before it ever wakes the extension. It holds metadata only.
//
// API confidence (verify against the SDK when first built):
//  * `ASCredentialIdentityStore.shared`, `getState(_:)` with `isEnabled`, `removeAllCredentialIdentities(_:)`: iOS 12 / macOS 10.15.
//  * `replaceCredentialIdentities(_:completion:)` and `removeCredentialIdentities(_:completion:)` taking
//    `[any ASCredentialIdentity]`: iOS 17 / macOS 14, the entry points that accept passkey identities beside password ones.
//    The completion handlers are used rather than the `async` forms, so the call does not depend on how the importer
//    translates `(Bool, Error?)`.

@available(iOS 17.0, macOS 14.0, *)
public struct ASIdentityStoreClient: IdentityStoreClient {
    public init() {}

    public func isEnabled() async -> Bool {
        await withCheckedContinuation { continuation in
            ASCredentialIdentityStore.shared.getState { state in
                continuation.resume(returning: state.isEnabled)
            }
        }
    }

    public func replaceAll(_ records: [IdentityRecord]) async throws {
        let entries = Self.entries(records)
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            ASCredentialIdentityStore.shared.replaceCredentialIdentities(entries) { success, error in
                Self.finish(continuation, success: success, error: error)
            }
        }
    }

    public func removeAll() async throws {
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            ASCredentialIdentityStore.shared.removeAllCredentialIdentities { success, error in
                Self.finish(continuation, success: success, error: error)
            }
        }
    }

    public func remove(_ records: [IdentityRecord]) async throws {
        let entries = Self.entries(records)
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            ASCredentialIdentityStore.shared.removeCredentialIdentities(entries) { success, error in
                Self.finish(continuation, success: success, error: error)
            }
        }
    }

    public func save(_ records: [IdentityRecord]) async throws {
        let entries = Self.entries(records)
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            ASCredentialIdentityStore.shared.saveCredentialIdentities(entries) { success, error in
                Self.finish(continuation, success: success, error: error)
            }
        }
    }

    private static func finish(_ continuation: CheckedContinuation<Void, Error>, success: Bool, error: Error?) {
        if let error {
            continuation.resume(throwing: error)
        } else if success {
            continuation.resume()
        } else {
            continuation.resume(throwing: ProviderError.failed("the identity store refused the change"))
        }
    }

    /// The system's identity objects for our records.
    static func entries(_ records: [IdentityRecord]) -> [any ASCredentialIdentity] {
        records.compactMap { record -> (any ASCredentialIdentity)? in
            switch record {
            case .password(let recordID, let service, let user):
                let type: ASCredentialServiceIdentifier.IdentifierType = service.kind == .domain ? .domain : .URL
                return ASPasswordCredentialIdentity(
                    serviceIdentifier: ASCredentialServiceIdentifier(identifier: service.identifier, type: type),
                    user: user,
                    recordIdentifier: recordID
                )
            case .passkey(let recordID, let rpID, let userName, let credentialID, let userHandle):
                return ASPasskeyCredentialIdentity(
                    relyingPartyIdentifier: rpID,
                    userName: userName,
                    credentialID: credentialID,
                    userHandle: userHandle,
                    recordIdentifier: recordID
                )
            case .oneTimeCode(let recordID, let service, let label):
                guard #available(iOS 18.0, macOS 15.0, *) else { return nil }
                let type: ASCredentialServiceIdentifier.IdentifierType = service.kind == .domain ? .domain : .URL
                return ASOneTimeCodeCredentialIdentity(
                    serviceIdentifier: ASCredentialServiceIdentifier(identifier: service.identifier, type: type),
                    label: label,
                    recordIdentifier: recordID
                )
            }
        }
    }
}
#endif
