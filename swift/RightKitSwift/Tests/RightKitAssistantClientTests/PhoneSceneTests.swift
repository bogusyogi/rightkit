#if os(iOS) || os(macOS)
import SwiftUI
import XCTest
@testable import RightKitAssistantClient

final class PhoneSceneTests: XCTestCase {
    func testTheLockIsCheckedBeforeTheComputersAreRead() {
        XCTAssertEqual(PhoneSceneStep.steps(for: .active), [.checkLock, .reloadComputers, .refreshAlerts])
        XCTAssertEqual(PhoneSceneStep.steps(for: .background), [.startLockClock])
        XCTAssertEqual(PhoneSceneStep.steps(for: .inactive), [])
    }
}
#endif
