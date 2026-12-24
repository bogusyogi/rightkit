import XCTest
@testable import RightKitAgentClient

final class TypedAnswerRuleTests: XCTestCase {
    func testASecretIsSentAsTypedButNeverEmptyOrTwice() {
        var request = CredentialRequestState(id: "c1", credentialLabel: "Token", reason: "")
        XCTAssertFalse(request.canSupply(""))
        XCTAssertTrue(request.canSupply(" "))
        request.beginSubmit()
        XCTAssertFalse(request.canSupply("secret"))
    }

    func testAnAnswerNeedsTextAndAWaitingRequest() {
        var request = ApprovalInteractionState(id: "q1", kind: .question, title: "Question")
        XCTAssertFalse(request.canAnswer(" \n"))
        XCTAssertTrue(request.canAnswer("yes"))
        XCTAssertTrue(request.keepsAnswerDraft)
        XCTAssertTrue(request.submit(.answer("yes")))
        XCTAssertFalse(request.canAnswer("yes"))
        XCTAssertFalse(request.keepsAnswerDraft)
    }

    func testTypedAnswersSurviveAChangeToTheSamePendingRequestOnly() {
        func state(_ id: String, _ status: ToolInteractions.InteractionStatus = .pending) -> ToolInteractions.ApprovalState {
            var state = ToolInteractions.ApprovalState()
            state.current = .question(ToolInteractions.QuestionRequest(id: id, questions: [
                ToolInteractions.QuestionItem(id: "a", header: nil, question: "A"),
                ToolInteractions.QuestionItem(id: "b", header: nil, question: "B"),
            ]))
            state.status = status
            return state
        }
        var noticed = state("q1")
        noticed.errorMessage = "Unable to submit response"
        XCTAssertEqual(state("q1").answerDrafts(["yes", "no"], carriedInto: noticed), ["yes", "no"])
        XCTAssertEqual(state("q1").answerDrafts(["yes"], carriedInto: noticed), ["yes", ""])
        XCTAssertEqual(state("q1").answerDrafts(["yes", "no"], carriedInto: state("q2")), ["", ""])
        XCTAssertEqual(state("q1").answerDrafts(["yes", "no"], carriedInto: state("q1", .submitting)), ["", ""])
        XCTAssertEqual(state("q1").answerDrafts(["yes"], carriedInto: ToolInteractions.ApprovalState()), [])
    }
}
