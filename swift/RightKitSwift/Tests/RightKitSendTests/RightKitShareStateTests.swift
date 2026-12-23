import XCTest
@testable import RightKitSend

final class RightKitShareStateTests: XCTestCase {
    func testTrustKeepsOnlyAllowAndDenyAndSkipsUnreadableDevices() throws {
        let json = #"{"defaultState":"yes","devices":[{"fingerprint":"a","state":"allow"},{"label":"no fingerprint"},{"fingerprint":"b","state":"maybe"}]}"#
        let trust = try JSONDecoder().decode(RightKitShareTrust.self, from: Data(json.utf8))
        XCTAssertEqual(trust.defaultState, "ask")
        XCTAssertEqual(trust.devices.map(\.state), ["allow", "ask"])
    }
}
