#if os(macOS)
import XCTest
@testable import RightKitSystem

final class RightKitResidentRecordsTests: XCTestCase {
    private var folder: URL!

    override func setUpWithError() throws {
        folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
    }

    override func tearDown() { try? FileManager.default.removeItem(at: folder) }

    private func write(_ text: String) throws -> URL {
        let file = folder.appendingPathComponent("record.json")
        try Data(text.utf8).write(to: file)
        return file
    }

    func testStopRequestedOnlyFromTheGivenTimeOn() throws {
        let file = try write(#"{"requestedMs": 2000}"#)
        XCTAssertTrue(RightKitResidentRecords.stopRequested(file: file, since: Date(timeIntervalSince1970: 2)))
        XCTAssertFalse(RightKitResidentRecords.stopRequested(file: file, since: Date(timeIntervalSince1970: 3)))
    }

    func testHeartbeatNeedsALivePidAndARecentStamp() throws {
        let now = Date()
        let ms = Int(now.timeIntervalSince1970 * 1000)
        let file = try write("{\"pid\": \(getpid()), \"updated_ms\": \(ms)}")
        XCTAssertTrue(RightKitResidentRecords.heartbeatIsFresh(file: file, now: now))
        XCTAssertFalse(RightKitResidentRecords.heartbeatIsFresh(file: file, now: now.addingTimeInterval(31)))
    }

    func testPauseBelongsToTheSupervisorThatWroteIt() throws {
        let now = Date(timeIntervalSince1970: 1000)
        let file = try write(#"{"version": 2, "pid": 42, "latchedUntilMs": 1060000}"#)
        XCTAssertEqual(RightKitResidentRecords.pauseSeconds(file: file, supervisorPid: 42, now: now), 60)
        XCTAssertNil(RightKitResidentRecords.pauseSeconds(file: file, supervisorPid: 43, now: now))
        XCTAssertNil(RightKitResidentRecords.pauseSeconds(file: file, supervisorPid: nil, now: now))
    }

    func testAPermanentLatchNeverCools() {
        let policy = RightKitRestartPolicy(latchCooldown: 600)
        var state = RightKitRestartState()
        state.latch(reason: "no")
        XCTAssertFalse(state.releaseIfCooled(now: Date().addingTimeInterval(3600), policy: policy))
        state.clearPermanentLatch()
        XCTAssertNil(state.latchReason)
    }

    func testACrashLatchReleasesAfterItsCooldown() {
        let policy = RightKitRestartPolicy(latchCooldown: 600)
        let now = Date(timeIntervalSince1970: 1000)
        var state = RightKitRestartState()
        for _ in 0..<5 { _ = state.recordExit(now: now, status: 1, policy: policy) }
        state.clearPermanentLatch()
        XCTAssertNotNil(state.latchReason)
        XCTAssertFalse(state.releaseIfCooled(now: now.addingTimeInterval(599), policy: policy))
        XCTAssertTrue(state.releaseIfCooled(now: now.addingTimeInterval(600), policy: policy))
    }
}
#endif
