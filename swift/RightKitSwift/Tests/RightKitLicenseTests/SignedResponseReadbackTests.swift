import CryptoKit
import Foundation
import XCTest
@testable import RightKitLicense

/// Synthetic signed server response, through the stored record on disk, to the authorization gate.
/// The signing key and device ids are made here and never reach billing or a keychain.
final class SignedResponseReadbackTests: XCTestCase {
    func testSignedResponseReadbackBindsAppLiveDeviceExpiryAndLeaseHash() throws {
        let signer = Curve25519.Signing.PrivateKey()
        let key = base64URL(signer.publicKey.rawRepresentation)
        let now = 1_790_000_000
        let liveDevice = "fixture-live-device"
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("license-readback-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let file = root.appendingPathComponent("license.json")

        func token(device: String = liveDevice) throws -> String {
            let payload = try JSONSerialization.data(withJSONObject: [
                "v": 2, "id": "fixture-license", "app": "example", "tier": "pro", "features": ["extra"],
                "device_id": device, "iat": now - 60, "exp": now + 60, "scope": "mobile",
            ] as [String: Any], options: [.sortedKeys])
            return base64URL(payload) + "." + base64URL(try signer.signature(for: payload))
        }
        func roundTrip(_ signedToken: String?, lease: Bool = false) throws -> StoredLicense {
            let response = LicenseServerResponse(
                ok: true, status: "active", activationToken: "fictional-activation", signedToken: signedToken,
                entitlements: LicenseEntitlements(tier: "pro", features: ["extra"]))
            let decoded = try JSONDecoder().decode(LicenseServerResponse.self, from: JSONEncoder().encode(response))
            var stored = LicenseActivationClient.license(from: decoded, deviceId: liveDevice, key: nil)
            if lease {
                stored.leaseId = "fixture-lease"
                stored.entitlementScope = "mobile"
            }
            try JSONEncoder().encode(stored).write(to: file, options: .atomic)
            return try JSONDecoder().decode(StoredLicense.self, from: Data(contentsOf: file))
        }
        func claims(_ license: StoredLicense, app: String = "example", device: String = liveDevice, at: Int = now) -> LicenseClaims? {
            license.authorizedClaims(publicKeyBase64url: key, app: app, deviceId: device, now: at)
        }

        let valid = try roundTrip(token())
        XCTAssertEqual(claims(valid)?.scope, "mobile")
        XCTAssertNil(claims(valid, app: "other-app"))
        XCTAssertNil(claims(valid, device: "other-live-device"))
        XCTAssertNil(claims(valid, at: now + 61))
        XCTAssertNil(claims(try roundTrip(nil)), "Unsigned Pro fields grant no access")
        XCTAssertNil(claims(try roundTrip(token(device: "other-live-device"))))
        let leased = try roundTrip(token(device: LicenseActivationClient.deviceIDHash(liveDevice)), lease: true)
        XCTAssertNotNil(claims(leased))
        XCTAssertNil(claims(leased, device: "other-live-device"))
        XCTAssertNil(claims(try roundTrip(token() + "corrupt")))
    }

    private func base64URL(_ data: Data) -> String {
        data.base64EncodedString()
            .replacingOccurrences(of: "+", with: "-")
            .replacingOccurrences(of: "/", with: "_")
            .trimmingCharacters(in: CharacterSet(charactersIn: "="))
    }
}
