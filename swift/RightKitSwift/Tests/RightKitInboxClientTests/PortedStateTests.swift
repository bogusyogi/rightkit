import RightKitPresentation
import XCTest
@testable import RightKitInboxClient

final class PortedStateTests: XCTestCase {
    func testOnlyAReceiptTheOtherSideTookClearsTheDraft() {
        for state in ["delivered", "sent", "queued", "held"] {
            XCTAssertEqual(LinkedChatReceiptState(rawValue: state)?.tookIt, true, state)
        }
        for state in ["refused", "unsupported", "unknown"] {
            XCTAssertEqual(LinkedChatReceiptState(rawValue: state)?.tookIt, false, state)
        }
        XCTAssertNil(LinkedChatReceiptState(rawValue: "other"))
    }

    func testScheduleMisfireWireNames() {
        XCTAssertEqual(ScheduleMisfire(rawValue: "catch_up"), .catchUp)
        XCTAssertEqual(ScheduleMisfire(rawValue: "coalesce"), .coalesce)
        XCTAssertEqual(ScheduleMisfire(rawValue: "skip"), .skip)
        XCTAssertNil(ScheduleMisfire(rawValue: ""))
    }
}
