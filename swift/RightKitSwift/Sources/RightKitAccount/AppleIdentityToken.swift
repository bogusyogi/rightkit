import Foundation
#if canImport(AuthenticationServices)
import AuthenticationServices

public extension AccountSessionStore {
    /// The identity token of a Sign in with Apple authorization, or nil when it carries none.
    static func appleIdentityToken(from authorization: ASAuthorization) -> String? {
        guard let credential = authorization.credential as? ASAuthorizationAppleIDCredential,
              let data = credential.identityToken else { return nil }
        return String(data: data, encoding: .utf8)
    }
}
#endif

public extension AccountDeviceRow {
    /// The server no longer counts this device: nothing to rename or remove.
    var isRemoved: Bool { state == "removed" || state == "revoked" }
}
