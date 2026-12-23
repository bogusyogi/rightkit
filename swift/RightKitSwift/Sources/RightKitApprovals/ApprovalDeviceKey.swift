#if canImport(CryptoKit) && canImport(LocalAuthentication) && !os(watchOS)
import Foundation
import LocalAuthentication
import RightKitCredentials

public struct ApprovalDeviceKey: Sendable {
    private let ownerKey: OwnerKey

    /// - Parameter applicationTag: names the permanent key in the keychain.
    public init(applicationTag: Data) {
        ownerKey = OwnerKey(
            storage: .permanentKey(applicationTag: applicationTag),
            policy: .userPresence,
            accessibility: .whenPasscodeSetThisDeviceOnly
        )
    }

    public enum Failure: Error, LocalizedError, Equatable {
        case unavailable
        case cancelled
        case failed

        public var errorDescription: String? {
            switch self {
            case .unavailable: return "This iPhone cannot hold an approval key. A passcode must be set."
            case .cancelled: return "Not confirmed. Nothing was sent."
            case .failed: return "The approval could not be signed."
            }
        }

        init(_ error: any Error) {
            switch error as? OwnerKey.Failure {
            case .unavailable: self = .unavailable
            case .cancelled: self = .cancelled
            case nil: self = .failed
            }
        }
    }

    @discardableResult
    public func enrolIfNeeded() throws -> Data {
        if let existing = ownerKey.enrolledPublicKey() { return existing }
        do {
            return try ownerKey.publicKey(context: LAContext())
        } catch {
            throw Failure(error)
        }
    }

    public func keyID(of publicKey: Data) -> String {
        OwnerKey.keyId(of: publicKey)
    }

    public func context(reason: String) -> LAContext {
        OwnerKey.makeContext(reason: reason, reuseDuration: 0)
    }

    public func sign(_ message: Data, context: LAContext) async throws -> Data {
        nonisolated(unsafe) let context = context
        let ownerKey = self.ownerKey
        return try await Task.detached(priority: .userInitiated) {
            guard ownerKey.isEnrolled else { throw Failure.unavailable }
            do {
                return try ownerKey.signDER(message, context: context)
            } catch {
                throw Failure(error)
            }
        }.value
    }
}
#endif
