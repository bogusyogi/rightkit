import Foundation
import RightKitRemoteDesktopViewer
import Testing
@testable import RightKitMeshLink

@Suite struct MeshLinkTests {
    private func makeTempDir() throws -> URL {
        let dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("rk-meshlink-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return dir
    }

    private func samplePeer() -> Peer {
        Peer(
            id: "dev_0123456789abcdef0123456789abcdef",
            endpointID: String(repeating: "a", count: 64),
            name: "Studio Mac",
            platform: "mac",
            relayURL: URL(string: "https://relay.example.com"),
            pairedAt: Date(timeIntervalSince1970: 1_700_000_000)
        )
    }

    @Test func pairingURICheckAcceptsValidSchemesAndRejectsMalformedOrOversizedURIs() throws {
        try PairingURI.check("meshlink://pair?code=abc", accepting: [])
        try PairingURI.check("  MESHLINK://pair?code=abc  \n", accepting: [])
        try PairingURI.check("prana://pair?code=abc", accepting: ["prana"])

        let rejected = [
            "",
            "not-a-uri",
            "https://pair?code=abc",
            "meshlink://join?code=abc",
            "meshlink://pair",
            "prana://pair?code=abc", // rejected when not in accepting set
            "meshlink://pair?pad=" + String(repeating: "x", count: 2050),
        ]
        for uri in rejected {
            #expect(
                throws: MeshLinkError(code: "invalid_uri", message: "That is not a pairing code.", retryable: false)
            ) {
                try PairingURI.check(uri, accepting: [])
            }
        }
    }

    @Test func meshLinkGuardsRejectInvalidPairingURIAndOversizedPayloadsBeforeFFI() async throws {
        let dir = try makeTempDir()
        defer { try? FileManager.default.removeItem(at: dir) }

        let link = MeshLink(
            stateDirectory: dir,
            relayURL: nil,
            deviceName: "Test Phone",
            keychainService: "com.orthiclabs.tests.meshlink.\(UUID().uuidString)",
            pairingALPN: "rk-pair/1",
            uriSchemes: ["prana"]
        )

        // Invalid URI fails at PairingURI.check before start() or any C FFI call.
        await #expect(
            throws: MeshLinkError(code: "invalid_uri", message: "That is not a pairing code.", retryable: false)
        ) {
            _ = try await link.beginPairing(uri: "https://example.com/pair?x=1")
        }

        // Oversized request body fails before start() or any C FFI call.
        let oversized = Data(repeating: 0x41, count: MeshLink.maxBodyBytes + 1)
        await #expect(
            throws: MeshLinkError(code: "too_large", message: "The request is too large.", retryable: false)
        ) {
            _ = try await link.request(peer: samplePeer(), alpn: "rk-rpc/1", body: oversized)
        }

        // Oversized stream opening frame fails cleanly with too_large before FFI.
        let stream = link.stream(peer: samplePeer(), alpn: "rk-rpc/1", open: oversized, reconnect: false)
        do {
            for try await _ in stream {
                Issue.record("oversized stream must not yield frames")
            }
            Issue.record("expected too_large error")
        } catch let error as MeshLinkError {
            #expect(error.code == "too_large")
            #expect(!error.retryable)
        }

        // Cancel and stop before start() are clean no-ops and never touch C FFI.
        await link.cancelPairing(id: "pair-1")
        await link.stop()
    }

    @Test func peerPeerStateAndTerminalRequestCodableContracts() throws {
        let peer = samplePeer()
        let encoded = try JSONEncoder().encode(peer)
        let decoded = try JSONDecoder().decode(Peer.self, from: encoded)
        #expect(decoded == peer)

        #expect(PeerState(rawValue: "connecting") == .connecting)
        #expect(PeerState(rawValue: "direct") == .direct)
        #expect(PeerState(rawValue: "relayed") == .relayed)
        #expect(PeerState(rawValue: "offline") == .offline)

        let error = MeshLinkError(code: "expired", message: "Code expired.", retryable: false)
        #expect(error.errorDescription == "Code expired.")

        let terminalReq = MeshTerminalRequest(peer: peer.id, alpn: "rk-term/1", user: "ada", mode: "new")
        #expect(terminalReq.host == "unix")
        #expect(terminalReq.cols == 80)
        #expect(terminalReq.rows == 24)
        let reqData = try JSONEncoder().encode(terminalReq)
        let reqObj = try #require(JSONSerialization.jsonObject(with: reqData) as? [String: Any])
        #expect(reqObj["peer"] as? String == peer.id)
        #expect(reqObj["alpn"] as? String == "rk-term/1")
        #expect(reqObj["cols"] as? Int == 80)
        #expect(reqObj["rows"] as? Int == 24)
    }

    @MainActor
    @Test func remoteDesktopTransportPreStartCommandsAreSafeNoOps() {
        let transport = MeshRemoteDesktopTransport(peer: samplePeer().id, alpn: "rk-desk/1")
        transport.requestControl()
        transport.releaseControl()
        transport.send(.pointer(x: 0.5, y: 0.5))
        transport.send(.button(.left, down: true, x: 0.5, y: 0.5))
        transport.send(.scroll(x: 0.5, y: 0.5, dx: 0, dy: -10))
        transport.send(.key(0x04, down: true))
        transport.requestKeyframe()
        transport.confirmGeometry(1)
        transport.stop()
    }
}
