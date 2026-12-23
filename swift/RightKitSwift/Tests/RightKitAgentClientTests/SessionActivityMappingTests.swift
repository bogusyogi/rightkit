import Foundation
import RightKitLiveActivity
import RightKitStore
import XCTest
@testable import RightKitAgentClient

final class SessionActivityMappingTests: XCTestCase {
    private let labels = SessionActivityLabels(approve: "Yes", deny: "No", reject: "Reject", working: "Working")

    func testAWaitingPlanAsksForAnAnswer() {
        let plan = ApprovalInteractionState(id: "p", kind: .plan, title: "Plan")
        XCTAssertEqual(
            SessionActivityStatus(.waiting(plan), labels: labels),
            .pending(requestID: "p", title: "Plan", detail: "", request: .plan, labels: labels))
    }

    func testWorkingWithoutTextTakesTheLabel() {
        XCTAssertEqual(SessionActivityStatus(.working(lastText: nil), labels: labels), .working(line: "Working"))
        XCTAssertEqual(SessionActivityStatus(.idle, labels: labels), .idle)
    }

    func testOnlyHTMLPreviewsRun() {
        XCTAssertEqual(ArtifactPreviewKind(artifactKind: "html-preview"), .html)
        XCTAssertEqual(ArtifactPreviewKind(artifactKind: "html"), .text)
        XCTAssertEqual(ArtifactPreviewKind(artifactKind: "plan"), .markdown)
        XCTAssertEqual(ArtifactPreviewKind(artifactKind: "diff"), .diff)
    }

    @MainActor
    func testComposerIsRefusedWhileATurnRuns() async {
        let model = SessionViewModel(
            sessionId: "s", daemonID: "d",
            client: DaemonClient(config: DaemonConfig(base: "https://example.invalid", token: "t")),
            didBecomeActive: Notification.Name("active"), didEnterBackground: Notification.Name("background"),
            outboxQueue: nil)
        model.turnRunning = true
        let result = await model.sendFromComposer(text: "hi", turnActiveMessage: "busy", failedMessage: "failed")
        XCTAssertEqual(result, .failed(message: "busy"))
        XCTAssertTrue(model.msgs.isEmpty)
    }
}
