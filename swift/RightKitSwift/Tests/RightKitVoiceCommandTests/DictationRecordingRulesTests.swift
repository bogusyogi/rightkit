import Foundation
import XCTest
import RightKitStore
@testable import RightKitVoiceCommand

private struct Held: Error, Equatable { let owner: String }

final class DictationRecordingRulesTests: XCTestCase {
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

    private func recordingStore() throws -> (DictationStateStore, cleanUp: () -> Void) {
        let suite = "rightkit.launch-recovery.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(suite, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let store = DictationStateStore(
            configuration: AppGroupConfiguration(groupID: suite, lockDirectory: directory, defaultsOverride: defaults),
            key: "state")
        XCTAssertTrue(store.write {
            $0.phase = .recording
            $0.sessionID = "old"
        })
        return (store, {
            defaults.removePersistentDomain(forName: suite)
            try? FileManager.default.removeItem(at: directory)
        })
    }

    @MainActor
    func testLaunchRecoveryReadsTheSnapshotThenTheLeaseThenTheControlState() throws {
        let (store, cleanUp) = try recordingStore()
        defer { cleanUp() }
        var reads: [String] = []
        DictationLaunchRecovery.run(
            store: store,
            lease: {
                reads.append("lease")
                // A snapshot read after this would no longer match the lease, and would be reset.
                store.write { $0.sessionID = "new" }
                return AppGroupOwnerLease(owner: "app", sessionID: "old", savedAt: Date())
            },
            controlState: {
                reads.append("controlState")
                return .idle
            },
            leaseTTL: 30,
            isRecordingLocally: {
                reads.append("local")
                return false
            },
            clearRecordingActive: { reads.append("clear") })
        XCTAssertEqual(reads, ["lease", "controlState", "local", "clear"])
        XCTAssertEqual(store.snapshot?.phase, .recording)
    }

    @MainActor
    func testLaunchRecoveryResetsOnlyWhatADeadRecordingLeft() throws {
        let (store, cleanUp) = try recordingStore()
        defer { cleanUp() }
        var cleared = 0
        func recover(_ state: RecordingControlState) {
            DictationLaunchRecovery.run(
                store: store, lease: { nil }, controlState: { state }, leaseTTL: 30,
                isRecordingLocally: { false }, clearRecordingActive: { cleared += 1 })
        }
        recover(.recording(sessionID: "old"))
        XCTAssertEqual(cleared, 0)
        XCTAssertEqual(store.snapshot?.phase, .recording)
        recover(.idle)
        XCTAssertEqual(cleared, 1)
        XCTAssertEqual(store.snapshot?.phase, .idle)
        XCTAssertNil(store.snapshot?.sessionID)
    }
}
