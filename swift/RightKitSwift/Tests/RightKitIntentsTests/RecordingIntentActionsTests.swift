import Foundation
import XCTest
@testable import RightKitIntents

private struct Busy: Error {}

@MainActor
private final class Driver: RightKitRecordingDriver {
    let processHandle = "test#1"
    var isRecording = true
    var calls: [String] = []
    func start(source: String) async throws { calls.append("start:\(source)") }
    func stopAndCopy(source: String) async throws -> String { calls.append("stop:\(source)"); return "local" }
    func cancel(source: String) async throws { calls.append("cancel:\(source)") }
    func toggle(source: String) async throws {}
}

@MainActor
final class RecordingIntentActionsTests: XCTestCase {
    func testStopRunsWhereTheRouteSays() async throws {
        let driver = Driver()
        let local = try await RecordingIntentActions.stop(
            route: .driver, driver: driver, source: "s", busy: Busy(), crossProcess: { _ in "remote" })
        XCTAssertEqual(local, .driver("local"))
        let remote = try await RecordingIntentActions.stop(
            route: .crossProcess, driver: driver, source: "s", busy: Busy(), crossProcess: { _ in "remote" })
        XCTAssertEqual(remote, .crossProcess("remote"))
        do {
            _ = try await RecordingIntentActions.stop(
                route: .rejectBusy, driver: driver, source: "s", busy: Busy(), crossProcess: { _ in "remote" })
            XCTFail("a busy recording must be refused")
        } catch is Busy {}
        XCTAssertEqual(driver.calls, ["stop:s"])
    }

    func testCancellationCancelsHereOrAcrossProcesses() async {
        let driver = Driver()
        var queued: [String] = []
        await RecordingIntentActions.cancelAfterIntentCancellation(
            driver: driver, source: "c", crossProcess: { queued.append($0) })
        await RecordingIntentActions.cancelAfterIntentCancellation(
            driver: nil, source: "c", crossProcess: { queued.append($0) })
        XCTAssertEqual(driver.calls, ["cancel:c"])
        XCTAssertEqual(queued, ["c"])
    }

    func testOnlyAForegroundContinuationWaits() async {
        let name = Notification.Name("test.active")
        let other = await RecordingIntentActions.waitForForeground(
            source: "stop_intent", isAppActive: { false }, didBecomeActive: name)
        XCTAssertNil(other)
        let active = await RecordingIntentActions.waitForForeground(
            source: "start_intent_foreground", isAppActive: { true }, didBecomeActive: name)
        XCTAssertEqual(active, 0)
        let timedOut = await RecordingIntentActions.waitForForeground(
            source: "start_intent_foreground", isAppActive: { false }, didBecomeActive: name,
            timeoutNanoseconds: 1_000_000)
        XCTAssertNotNil(timedOut)
    }
}
