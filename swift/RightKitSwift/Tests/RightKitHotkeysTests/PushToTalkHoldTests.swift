import XCTest
@testable import RightKitHotkeys

@MainActor
private final class Host: HardwareRecordingHost {
    var isCaptureRecording = false
    var isCaptureTranscribing = false
    var captureSessionID: String?
    var calls: [String] = []
    func startCapture() async { calls.append("start"); isCaptureRecording = true; captureSessionID = "one" }
    func stopCapture() async { calls.append("stop"); isCaptureRecording = false }
    func cancelCapture() async { calls.append("cancel"); isCaptureRecording = false }
    func toggleCapture() async { calls.append("toggle") }
}

@MainActor
final class PushToTalkHoldTests: XCTestCase {
    private func settle() async throws { try await Task.sleep(for: .milliseconds(50)) }

    private func controller(_ host: Host) -> PushToTalkHoldController {
        let hold = PushToTalkHoldController(armDelayMilliseconds: 0)
        hold.host = host
        hold.isSceneActive = true
        return hold
    }

    func testReleaseStopsTheSessionItStarted() async throws {
        let host = Host()
        let hold = controller(host)
        hold.selectedKeyChanged(1, pressed: true) { true }
        try await settle()
        hold.selectedKeyChanged(1, pressed: false) { true }
        try await settle()
        XCTAssertEqual(host.calls, ["start", "stop"])
    }

    func testChordCancelsAnOwnedSession() async throws {
        let host = Host()
        let hold = controller(host)
        hold.selectedKeyChanged(1, pressed: true) { true }
        try await settle()
        hold.otherKeyPressed { true }
        try await settle()
        XCTAssertEqual(host.calls, ["start", "cancel"])
    }

    func testReleaseLeavesAnotherSessionRunning() async throws {
        let host = Host()
        let hold = controller(host)
        hold.selectedKeyChanged(1, pressed: true) { true }
        try await settle()
        host.captureSessionID = "two"
        hold.selectedKeyChanged(1, pressed: false) { true }
        try await settle()
        XCTAssertEqual(host.calls, ["start"])
    }
}
