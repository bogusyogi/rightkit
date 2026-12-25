import XCTest
@testable import RightKitMeshClient

private actor SentTexts: SendClient {
    private(set) var texts: [String] = []
    func sendText(_ text: String, to computer: Computer) async throws -> String? { texts.append(text); return nil }
    func sendFiles(_ urls: [URL], to computer: Computer, progress: @Sendable (Double) -> Void) async throws -> SentFiles {
        throw CancellationError()
    }
}

@MainActor
final class SessionRulesTests: XCTestCase {
    func testABlankDraftIsKeptAndNotSent() async {
        let client = SentTexts()
        let job = SendJob(wording: SendWording(
            nothingToPaste: "", sendingText: { $0 }, textOnClipboard: { $0 }, sent: "", sentSavedIn: "",
            sentSavedTo: "", sentItems: { "\($0)" }, sentItemsSavedIn: { "\($0)" }, items: { "\($0)" },
            files: { "\($0)" }, folders: { "\($0)" }, joiner: "", sending: { what, _ in what }, preparing: { $0 },
            photosUnreadable: "", cancelled: "", problem: { _, _ in "" }))
        let computer = Peer(id: "p", name: "Desk", platform: .mac, online: true)
        job.draft = " \n"
        XCTAssertFalse(job.canSendDraft)
        job.sendDraft(to: computer, client: client)
        XCTAssertEqual(job.draft, " \n")
        XCTAssertEqual(job.phase, .idle)
        job.draft = " hello "
        job.sendDraft(to: computer, client: client)
        XCTAssertEqual(job.draft, "")
        XCTAssertTrue(job.isBusy)
    }

    func testASheetStaysWhileAnAnswerIsUnderWay() {
        XCTAssertTrue(ApprovalStage.sending.blocksDismissal)
        XCTAssertFalse(ApprovalStage.review.blocksDismissal)
        XCTAssertFalse(ApprovalStage.done("", ok: true).blocksDismissal)
        #if canImport(LocalAuthentication) && !os(watchOS)
        XCTAssertTrue(AdminApprovalFlow.Stage.sending.blocksDismissal)
        XCTAssertTrue(AdminApprovalFlow.Stage.running.blocksDismissal)
        XCTAssertFalse(AdminApprovalFlow.Stage.password.blocksDismissal)
        #endif
    }
}
