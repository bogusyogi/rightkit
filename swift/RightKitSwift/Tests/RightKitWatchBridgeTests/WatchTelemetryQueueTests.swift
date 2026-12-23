import XCTest
@testable import RightKitWatchBridge

final class WatchTelemetryQueueTests: XCTestCase {
    func testEventsAreHeldUntilEnabledAndCapped() throws {
        let suite = NSTemporaryDirectory() + "telemetry-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        var sent: [String] = []
        let queue = WatchTelemetryQueue(pendingKey: "p", enabledKey: "e", limit: 2, defaults: defaults) { payloads in
            sent += payloads.compactMap { $0["event"] as? String }
            return true
        }
        for event in ["a", "b", "c"] { queue.record(event) }
        XCTAssertEqual(sent, [])
        queue.setTransferEnabled(true)
        XCTAssertEqual(sent, ["b", "c"])
    }

    func testRecordingOutranksPending() {
        XCTAssertEqual(WatchRecordRelevance.forState(isRecording: true, pendingCount: 3)?.score, 100)
        XCTAssertEqual(WatchRecordRelevance.forState(isRecording: false, pendingCount: 9)?.duration, 300)
        XCTAssertNil(WatchRecordRelevance.forState(isRecording: false, pendingCount: 0))
    }
}
