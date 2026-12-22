#if canImport(LocalAuthentication)
import Foundation
import RightKitCredentials

/// `UserVerifier` over LocalAuthentication, for the engine path (the engine takes the verification as a fact): Touch ID or
/// Face ID, or on a Mac the account password.
public struct LocalAuthenticationVerifier: UserVerifier {
    public init() {}

    public func verify(reason: String) async throws {
        switch await UserVerification.verify(reason: reason, biometricsOnly: false) {
        case .verified: return
        case .cancelled: throw ProviderError.userCancelled
        case .failed, .unavailable: throw ProviderError.verificationFailed
        }
    }
}
#endif
