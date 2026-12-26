#if os(macOS)
import XCTest
@testable import RightKitApprovals

final class DevicePairingCodeTests: XCTestCase {
    @MainActor
    func testTheCodeIsReadOutInTwoHalves() throws {
        let pending = try XCTUnwrap(DevicePairingFlow.Pending([
            "pairingId": "p", "code": "01234567", "deviceName": "n", "platform": "ios", "deviceId": "d",
            "keyFingerprint": "f", "stage": "code", "expiresAtMs": 2,
        ], nowMs: 1))
        XCTAssertEqual(pending.groupedCode, "0123 4567")
    }
}
#endif
