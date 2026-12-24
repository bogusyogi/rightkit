import XCTest
@testable import RightKitIntents

private struct StopFailed: Error {}
private struct Reported: Error {}

@MainActor
final class RecordingIntentStopReportingTests: XCTestCase {
    func testAFailureIsTracedThenThrownAsReported() async {
        var log: [String] = []
        do {
            _ = try await RecordingIntentActions.reportingStop(
                { throw StopFailed() },
                failed: { log.append($0 is StopFailed ? "traced" : "other") },
                report: { _ in
                    log.append("reported")
                    return Reported()
                }
            )
            XCTFail("the stop failed")
        } catch {
            XCTAssertTrue(error is Reported)
        }
        XCTAssertEqual(log, ["traced", "reported"])
    }

    func testAStopThatWorksIsNotReported() async throws {
        var log: [String] = []
        let transcript = try await RecordingIntentActions.reportingStop(
            { "words" },
            failed: { _ in log.append("traced") },
            report: { $0 }
        )
        XCTAssertEqual(transcript, "words")
        XCTAssertEqual(log, [])
    }
}
