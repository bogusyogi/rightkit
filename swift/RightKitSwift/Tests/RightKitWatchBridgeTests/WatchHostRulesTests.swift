import Foundation
import XCTest
@testable import RightKitWatchBridge

private final class Log: @unchecked Sendable {
    var phases: [String] = []
}

final class WatchHostRulesTests: XCTestCase {
    func testElapsedText() {
        XCTAssertEqual(WatchElapsedText.text(-4, showsHours: true), "00:00")
        XCTAssertEqual(WatchElapsedText.text(65.9, showsHours: true), "01:05")
        XCTAssertEqual(WatchElapsedText.text(3_725, showsHours: true), "1:02:05")
        XCTAssertEqual(WatchElapsedText.text(3_725, showsHours: false), "62:05")
    }

    func testWakeHintWarmsUnlessSavingResources() async {
        let log = Log()
        let warmed = expectation(description: "warmed")
        WatchPrewarmPolicy.wakeHint(
            prefersReducedUsage: { false }, deferred: { log.phases.append($0) }, warm: { warmed.fulfill() }
        )("recording")
        await fulfillment(of: [warmed], timeout: 2)
        XCTAssertEqual(log.phases, [])
        WatchPrewarmPolicy.wakeHint(
            prefersReducedUsage: { true }, deferred: { log.phases.append($0) }, warm: {}
        )("starting")
        XCTAssertEqual(log.phases, ["starting"])
    }
}
