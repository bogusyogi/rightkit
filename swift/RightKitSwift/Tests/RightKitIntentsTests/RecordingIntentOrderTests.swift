import XCTest
@testable import RightKitIntents

private struct Busy: Error {}
private struct Refused: Error {}

@MainActor
final class RecordingIntentOrderTests: XCTestCase {
    func testPermissionComesAfterForegrounding() async throws {
        var log: [String] = []
        try await RecordingIntentActions.prepareStart(
            askForForeground: { log.append("foreground") },
            ensurePermission: { log.append("permission") },
            stage: { log.append($0) })
        XCTAssertEqual(log, [
            "permission_context_entered", "foreground", "permission_context_checked", "permission",
            "permission_ready",
        ])
    }

    func testDispatchQueuesWithoutADriver() async throws {
        var log: [String] = []
        try await RecordingIntentActions.dispatch(
            driver: String?.none, crossProcess: { log.append("queue") },
            willUseDriver: { log.append("entered") }, perform: { log.append($0) })
        try await RecordingIntentActions.dispatch(
            driver: "driver", crossProcess: { log.append("queue") },
            willUseDriver: { log.append("entered") }, perform: { log.append($0) })
        XCTAssertEqual(log, ["queue", "entered", "driver"])
    }

    func testOnlyABackgroundStartIsRetriedInTheForeground() async throws {
        for (background, expected) in [(false, ["a"]), (true, ["a", "will", "continue", "a_foreground"])] {
            var log: [String] = []
            try? await RecordingIntentActions.startFromIntent(
                source: "a",
                start: { source in
                    log.append(source)
                    if source == "a" { throw Refused() }
                },
                isBackground: { background },
                mayContinue: { _ in true },
                willContinue: { _, _ in log.append("will") },
                continueInForeground: { _ in log.append("continue") })
            XCTAssertEqual(log, expected)
        }
    }

    func testToggle() async throws {
        var log: [String] = []
        func toggle(busy: Bool, recording: Bool) async throws -> RecordingIntentActions.ToggleResult {
            try await RecordingIntentActions.toggle(
                isBusy: busy, isRecording: recording, driver: nil, driverIsRecording: nil, source: "t",
                busy: Busy(),
                crossProcess: { log.append("queue:\($0)"); return "text" },
                start: { log.append("start") })
        }
        do {
            _ = try await toggle(busy: true, recording: true)
            XCTFail("busy must refuse")
        } catch {
            XCTAssertTrue(error is Busy)
        }
        let stopped = try await toggle(busy: false, recording: true)
        XCTAssertEqual(stopped, .stoppedAcrossProcesses("text"))
        let started = try await toggle(busy: false, recording: false)
        XCTAssertEqual(started, .started)
        XCTAssertEqual(log, ["queue:t", "start"])
    }
}
