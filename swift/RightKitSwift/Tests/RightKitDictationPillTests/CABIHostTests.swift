#if os(macOS)
import RightKitPillCABI
import XCTest
@testable import RightKitDictationPill

final class CABIHostTests: XCTestCase {
    override func tearDown() {
        rightkit_pill_callbacks_store(RightKitPillCallbackTable())
        super.tearDown()
    }

    func testMissingCallbacksAnswerTheDefaults() {
        rightkit_pill_callbacks_store(RightKitPillCallbackTable())
        let host = RightKitPillHost.cCallbackTable()
        XCTAssertFalse(host.copyText("a"))
        XCTAssertEqual(host.copyLast(), .failed)
        XCTAssertEqual(host.terminalErrorGeneration(), -1)
        XCTAssertFalse(host.splashStalled(5))
        host.openHub(1)
    }

    func testTheTableStoredLastIsReadAtCallTime() {
        let host = RightKitPillHost.cCallbackTable()
        var table = RightKitPillCallbackTable()
        table.copy_text = { text in text.map { String(cString: $0) } == "a" ? 0 : 2 }
        table.copy_last = { 1 }
        table.terminal_error_generation = { 7 }
        table.splash_stalled = { waited in waited > 3 ? 1 : 0 }
        rightkit_pill_callbacks_store(table)
        XCTAssertTrue(host.copyText("a"))
        XCTAssertFalse(host.copyText("b"))
        XCTAssertEqual(host.copyLast(), .empty)
        XCTAssertEqual(host.terminalErrorGeneration(), 7)
        XCTAssertTrue(host.splashStalled(4))
        XCTAssertFalse(host.splashStalled(3))
    }
}
#endif
