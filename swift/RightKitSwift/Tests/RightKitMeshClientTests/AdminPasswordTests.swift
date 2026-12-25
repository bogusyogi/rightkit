#if canImport(LocalAuthentication) && !os(watchOS)
import LocalAuthentication
import RightKitApprovals
import XCTest
@testable import RightKitMeshClient

private struct KeyStub: AdminApprovalKey {
    var remembered = false
    var isEnrolled: Bool { false }
    func sign(_ message: Data, reason: String) async throws -> Data { Data() }
    func publicKeyData() throws -> Data { Data() }
    func keyID(of publicKey: Data) -> String { "" }
    func failureMessage(for error: any Error) -> String? { nil }
    func context(reason: String) -> LAContext { LAContext() }
    func sign(_ message: Data, context: LAContext) async throws -> Data { Data() }
    func remembers(computer: String) -> Bool { remembered }
    func setRemembers(_ on: Bool, computer: String) {}
    func hasSavedPassword(computer: String) -> Bool { remembered }
    func savePassword(_ password: Data, computer: String) throws {}
    func savedPassword(computer: String, context: LAContext) async -> Data? { nil }
    func forgetPassword(computer: String) {}
}

/// Nothing here reaches a computer.
private struct ApprovalStub: ApprovalMeshClient {
    func chatConfirmChallenge(peer: Peer, request: ChatConfirmRequest) async throws -> AdminChallenge { throw CancellationError() }
    func chatConfirmApprove(peer: Peer, request: ChatConfirmRequest, signature: AdminSignature) async throws { throw CancellationError() }
    func chatConfirmStatus(peer: Peer, request: ChatConfirmRequest) async throws -> String { throw CancellationError() }
    func chatConfirmDecline(peer: Peer, request: ChatConfirmRequest) async throws { throw CancellationError() }
    func approvalAttachment(peer: Peer, approval: StructuredApproval) async throws -> Data { throw CancellationError() }
    func approvalChallenge(peer: Peer, approval: StructuredApproval) async throws -> AdminChallenge { throw CancellationError() }
    func approvalApprove(peer: Peer, approval: StructuredApproval, signature: AdminSignature, grant: ApprovalGrant) async throws { throw CancellationError() }
    func approvalDecline(peer: Peer, approval: StructuredApproval) async throws { throw CancellationError() }
    func adminChallenge(peer: Peer, request: AdminRequest) async throws -> AdminChallenge { throw CancellationError() }
    func adminApprove(peer: Peer, request: AdminRequest, password: Data?, signature: AdminSignature?) async throws { throw CancellationError() }
    func adminDecline(peer: Peer, request: AdminRequest) async throws { throw CancellationError() }
    func adminProgress(peer: Peer, id: String) async throws -> AdminProgress { throw CancellationError() }
    func adminOfferKey(peer: Peer, publicKey: Data) async throws { throw CancellationError() }
}

@MainActor
final class AdminPasswordTests: XCTestCase {
    private func makeFlow(key: KeyStub) -> AdminApprovalFlow {
        AdminApprovalFlow(
            client: ApprovalStub(),
            computer: Peer(id: "p", name: "Desk", platform: .mac, online: true),
            request: AdminRequest(
                id: "r", machine: "Desk", command: "true", folder: nil, reason: "", agent: "",
                commandHash: "", expires: .now, triesLeft: 3, lastError: nil),
            key: key,
            domains: ApprovalDomains(operation: "o", payload: "p", confirmApprove: "c", adminApprove: "a"),
            wording: AdminApprovalWording(
                reason: { $0 + $1 }, notConfirmed: "", savedPasswordUnreadable: "", noApprovingDevice: { $0 },
                unreachable: { $0 }, wrongPassword: "", ranTooLong: "", finished: { "\($0)" }, noExitCode: "",
                denied: "", expired: "", lostContact: { $0 }))
    }

    func testARememberedPasswordIsTypedAgainOnceTheApprovalKeyIsGone() async {
        let flow = makeFlow(key: KeyStub(remembered: true))
        await flow.approve(needsPassword: true, confirmOwner: { _ in true }, refreshed: {})
        XCTAssertEqual(flow.stage, .password)
    }

    func testTypedPasswordIsDroppedWhenInactive() {
        let flow = makeFlow(key: KeyStub())
        flow.password = "secret"
        flow.sceneChanged(active: true)
        XCTAssertEqual(flow.password, "secret")
        flow.sceneChanged(active: false)
        XCTAssertEqual(flow.password, "")
    }
}
#endif
