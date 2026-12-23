import XCTest
@testable import RightKitAgentClient

final class ConnectionDiagnosticsTests: XCTestCase {
    private let copy = ConnectionDiagnosticsCopy(
        pairingTitle: "pairing", notPairedDetail: "none", notPairedHint: "pair",
        pairedDetail: { "\($0) \($1)" }, endpointTitle: "endpoint",
        invalidEndpointDetail: { $0 }, invalidEndpointHint: "fix", transportTitle: "transport",
        encryptedDetail: "tls", unencryptedDetail: "plain", unencryptedHint: "trust",
        connectionTitle: "connection", onlineDetail: "online", connectingDetail: "connecting",
        connectingHint: "wait", offlineHint: "retry", unauthorizedDetail: "rejected",
        unauthorizedHint: "again", cancelledDetail: "cancelled"
    )

    func testNoPairedDaemonIsOneFailingCheck() {
        let checks = ConnectionDiagnosticsRunner.run(daemon: nil, lifecycle: .idle, copy: copy)
        XCTAssertEqual(checks.map(\.id), ["pairing"])
        XCTAssertEqual(checks.first?.status, .fail)
        XCTAssertEqual(checks.first?.recoveryHint, "pair")
    }

    func testStatusDescribesItself() {
        XCTAssertEqual("\(DiagnosticCheck.Status.warn)", "warn")
    }
}
