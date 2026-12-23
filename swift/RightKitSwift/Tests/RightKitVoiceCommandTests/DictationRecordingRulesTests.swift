import Foundation
import XCTest
import RightKitStore
@testable import RightKitVoiceCommand

private struct Held: Error, Equatable { let owner: String }

final class DictationRecordingRulesTests: XCTestCase {
    func testStopReasonLogNames() {
        XCTAssertEqual(DictationStopReason.allCases.map(\.logName),
                       ["manual", "interruption", "route_changed", "duration_limit", "retry"])
    }

    @MainActor
    func testDeferredWorkWaitsWhileBusy() async {
        var runs = 0
        let process: @MainActor () async -> String = { runs += 1; return "done" }
        for (recording, transcribing) in [(true, false), (false, true)] {
            let held = await DictationDeferredWork.runWhenIdle(
                isRecording: recording, isTranscribing: transcribing, queuedStatus: "queued", process: process)
            XCTAssertEqual(held.status, "queued")
            XCTAssertFalse(held.ran)
        }
        XCTAssertEqual(runs, 0)
        let ran = await DictationDeferredWork.runWhenIdle(
            isRecording: false, isTranscribing: false, queuedStatus: "queued", process: process)
        XCTAssertEqual(ran.status, "done")
        XCTAssertTrue(ran.ran)
        XCTAssertEqual(runs, 1)
    }

    func testOwnershipIsAboutOtherLiveOwners() {
        XCTAssertFalse(RecordingOwnership.isOtherProcess(nil, handle: "a#1"))
        XCTAssertFalse(RecordingOwnership.isOtherProcess("a#1", handle: "a#1"))
        XCTAssertTrue(RecordingOwnership.isOtherProcess("b#2", handle: "a#1"))
        XCTAssertNil(RecordingOwnership.liveOwner(of: nil, ttl: 30))
        XCTAssertTrue(RecordingOwnership.processHandle.contains("#"))
    }
}
