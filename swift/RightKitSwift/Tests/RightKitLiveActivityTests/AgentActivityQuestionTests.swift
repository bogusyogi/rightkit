import Testing
@testable import RightKitLiveActivity

private struct Content: AgentActivityContent {
    var kind = AgentActivityUpdateKind.needsYou.rawValue
    var requestId: String? = "r"
    var options = ["No", "Yes"]
    var refusal: String? = "No"
}

@Test func onlyAWaitingRequestWithChoicesCanBeAnswered() {
    #expect(Content().question?.requestId == "r")
    #expect(Content(kind: "working").question == nil)
    #expect(Content(requestId: nil).question == nil)
    #expect(Content(options: []).question == nil)
}

@Test func theRefusingChoiceIsMarkedWhateverItsLabel() {
    #expect(Content().question?.options.map(\.refuses) == [true, false])
}

@Test func eachRequestNamesItsOwnRefusal() {
    let labels = SessionActivityLabels(approve: "Yes", deny: "Deny", reject: "Reject", working: "Working")
    func status(_ request: SessionActivityRequest) -> SessionActivityStatus {
        .pending(requestID: "r", title: "t", detail: "d", request: request, labels: labels)
    }
    #expect(status(.toolApproval) == .waiting(
        requestId: "r", title: "t", detail: "d", options: ["Deny", "Yes"], refusal: "Deny", isPermission: true))
    #expect(status(.plan) == .waiting(
        requestId: "r", title: "t", detail: "d", options: ["Reject", "Yes"], refusal: "Reject", isPermission: false))
    #expect(status(.question) == .waiting(
        requestId: "r", title: "t", detail: "d", options: [], refusal: nil, isPermission: false))
}
