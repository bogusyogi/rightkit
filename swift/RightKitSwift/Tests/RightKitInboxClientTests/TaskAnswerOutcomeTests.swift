#if os(macOS)
import XCTest
@testable import RightKitInboxClient

@MainActor
final class TaskAnswerOutcomeTests: XCTestCase {
    private func outcome(status: String, text: String? = nil, code: String? = nil,
                         message: String? = nil) -> TaskAnswerFlow.Outcome {
        TaskAnswerFlow.Answer(taskID: "t", kind: "k", status: status, text: text, failureCode: code,
                              failureMessage: message, isOfRunningKind: false).outcome
    }

    func testTheOutcomeOfAnEndedTask() {
        XCTAssertEqual(outcome(status: "cancelled"), .stopped)
        XCTAssertEqual(outcome(status: "failed", code: "cancelled"), .stopped)
        XCTAssertEqual(outcome(status: "succeeded", text: ""), .succeeded(text: ""))
        XCTAssertEqual(outcome(status: "failed", code: "agent_not_signed_in", message: "m"), .notSignedIn)
        XCTAssertEqual(outcome(status: "failed", code: "other", message: "m"), .failed(message: "m"))
        XCTAssertEqual(outcome(status: "uncertain"), .failed(message: nil))
    }
}
#endif
