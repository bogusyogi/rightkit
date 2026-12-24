#if canImport(Observation) && canImport(Combine) && canImport(AuthenticationServices)
import CryptoKit
import Foundation
import RightKitLicense
import Testing
@testable import RightKitAccount

@MainActor
private final class NoStore: ProStorefront {
    var hasActivePurchase: Bool { false }
    var hasPro: Bool { false }
    var storeKitAuthorizationProof: (signedTransaction: String, signedMobileTransaction: String?)? { nil }
    func recordServerVerifiedFullLicenseKey(_ key: String?) {}
    func markDeviceAuthorizationGranted() {}
    func markDeviceAuthorizationDenied() {}
    func configure() async {}
    func refreshEntitlements() async {}
    func restore() async {}
}

private struct NoBridgeTokens: ProBridgeTokenStoring {
    var isSyncEnabled: Bool { false }
    func read() -> String? { nil }
    func write(_ token: String) throws {}
    func delete() throws {}
}

private struct NoSession: AccountSessionKeyStoring {
    func read() -> StoredAccountSession? { nil }
    func write(_ session: StoredAccountSession) throws {}
    func clear() {}
}

private func base64url(_ data: Data) -> String {
    data.base64EncodedString().replacingOccurrences(of: "+", with: "-")
        .replacingOccurrences(of: "/", with: "_").replacingOccurrences(of: "=", with: "")
}

private func proToken(_ key: Curve25519.Signing.PrivateKey) throws -> String {
    let payload = try JSONSerialization.data(withJSONObject: [
        "v": 2, "id": "lic", "app": "coderight", "tier": "pro", "features": ["routing"],
        "device_id": "dev", "iat": 1_700_000_000, "exp": 4_000_000_000,
    ] as [String: Any])
    return base64url(payload) + "." + base64url(try key.signature(for: payload))
}

@MainActor
private func coordinator(publicKey: String, unusable: String = "") -> ProSessionCoordinator<NoStore> {
    let site = URL(string: "https://example.invalid")!
    return ProSessionCoordinator(
        appID: "coderight",
        names: ProSessionStorageNames(tokenService: "test", tokenAccount: "test", deviceIDAccount: "test"),
        copy: ProSessionCopy(
            appleCredentialUnusable: unusable, appleSignInNotFinished: { $0 }, signedInWithApple: "",
            appleSignInFailed: { $0 }, signedOut: "", accountDeleted: "", accountNotDeleted: { $0 },
            purchaseLinked: "", purchaseNotLinked: { $0 }, activateFirst: ""),
        deviceIdUnavailable: CancellationError(),
        storeKit: NoStore(),
        leaseStore: InMemoryLicenseStore(),
        publicKeyBase64url: publicKey,
        deviceId: { "dev" },
        bridgeGate: BridgeConsumptionGate(storage: UserDefaultsLicenseDeviceState(), namespace: "test"),
        bridgeTokens: NoBridgeTokens(),
        bridge: ContinuityBridgeClient(app: "coderight", baseURL: site),
        account: AccountSessionModel(
            baseURL: site, app: "coderight", linkRefused: "", keyStore: NoSession(), transport: URLSession.shared),
        links: DeviceProLinkClient(
            site: site, app: "coderight", transport: URLSession.shared, windowsCodeRefused: { "\($0)" }),
        resolutionMessages: ProResolutionMessages())
}

@MainActor
@Test func aLicenseTokenIsCheckedAgainstTheInjectedKeyOnly() throws {
    let injected = Curve25519.Signing.PrivateKey()
    let pro = coordinator(publicKey: base64url(injected.publicKey.rawRepresentation))
    #expect(pro.verify(token: try proToken(injected))?.isPro == true)
    #expect(pro.verify(token: try proToken(Curve25519.Signing.PrivateKey())) == nil)
    #expect(coordinator(publicKey: "").verify(token: try proToken(injected)) == nil)
}

@MainActor
@Test func anAuthorizationWithoutAnAppleCredentialIsReportedAsUnusable() async {
    for credential in [nil, AppleIdentityCredential(identityToken: nil)] {
        let pro = coordinator(publicKey: "", unusable: "unusable")
        await pro.signInWithApple(credential)
        #expect(pro.accountMessage == "unusable")
    }
}
#endif
