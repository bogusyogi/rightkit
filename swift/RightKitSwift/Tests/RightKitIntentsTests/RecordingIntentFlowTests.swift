import XCTest
@testable import RightKitIntents

final class RecordingIntentFlowTests: XCTestCase {
    private enum Action: Hashable, Sendable { case open, stop }
    private struct Refused: Error {}

    func testDeepLinkRoundTripAndAliases() {
        let routes = DeepLinkRoutes<Action>(scheme: "app", routes: [(.open, ["open"]), (.stop, ["stop-copy", "stop"])])
        XCTAssertEqual(routes.url(for: .stop)?.absoluteString, "app://stop-copy")
        XCTAssertEqual(routes.action(for: URL(string: "app://stop")!), .stop)
        XCTAssertNil(routes.action(for: URL(string: "other://stop")!))
    }

    func testStopRoutes() {
        XCTAssertEqual(RecordingStopRoute.stop(isBusy: true, isRecording: true, driverIsRecording: true), .rejectBusy)
        XCTAssertEqual(RecordingStopRoute.stop(isBusy: false, isRecording: true, driverIsRecording: false), .crossProcess)
        XCTAssertEqual(RecordingStopRoute.stop(isBusy: false, isRecording: false, driverIsRecording: false), .driver)
        XCTAssertEqual(RecordingStopRoute.stop(isBusy: false, isRecording: false, driverIsRecording: nil), .crossProcess)
        XCTAssertEqual(RecordingStopRoute.toggleStop(driverIsRecording: false), .crossProcess)
    }

    @MainActor
    func testRefusedStartRetriesInForeground() async throws {
        var sources: [String] = []
        try await ForegroundStartRetry.start(
            source: "intent",
            start: { source in
                sources.append(source)
                if sources.count == 1 { throw Refused() }
            },
            shouldContinue: { _ in true },
            willContinue: { _ in },
            continueInForeground: { _ in }
        )
        XCTAssertEqual(sources, ["intent", "intent_foreground"])
    }
}
