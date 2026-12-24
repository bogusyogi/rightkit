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
}
