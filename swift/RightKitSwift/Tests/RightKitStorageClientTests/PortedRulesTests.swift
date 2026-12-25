import Foundation
import XCTest
@testable import RightKitStorageClient

final class PortedRulesTests: XCTestCase {
    func testOnlySafeIsSafe() {
        XCTAssertEqual(StorageRisk("safe"), .safe)
        for risk in ["review", "", "Safe", "other"] {
            XCTAssertEqual(StorageRisk(risk), .review, risk)
        }
    }

    func testActingNeedsIdleAndItems() {
        XCTAssertTrue(CleanupModel.canAct(busy: false, items: 1))
        XCTAssertFalse(CleanupModel.canAct(busy: true, items: 1))
        XCTAssertFalse(CleanupModel.canAct(busy: false, items: 0))
    }

    func testSwitchesAreReadFromNotchState() {
        let switches = StorageSwitches(notchState: Data(#"{"settings":{"storageScan":false}}"#.utf8))
        XCTAssertEqual(switches?.storageScan, false)
        XCTAssertNil(switches?.autoScan)
        XCTAssertNil(StorageSwitches(notchState: Data("no".utf8)))
    }
}
