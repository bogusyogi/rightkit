#if os(iOS)
import Foundation
import RightKitAgentClient
import RightKitMeshLink
import Testing
@testable import RightKitAgentMeshLink

@Suite struct AgentMeshLinkTests {
    private func makeHost(stateDirectory: URL) -> MeshLinkTransportHost {
        MeshLinkTransportHost(
            stateDirectory: stateDirectory,
            keychainService: "com.orthiclabs.tests.agentmesh.\(UUID().uuidString)",
            sessionALPN: "rk-agent/1",
            pairingALPN: "rk-pair/1",
            uriSchemes: ["coderight"],
            notPairedMessage: "Computer is not paired."
        )
    }

    @Test func transportHostFieldsAndAvailability() {
        let dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("rk-agentmesh-host-\(UUID().uuidString)", isDirectory: true)
        let host = makeHost(stateDirectory: dir)
        #expect(host.stateDirectory == dir)
        #expect(host.sessionALPN == "rk-agent/1")
        #expect(host.pairingALPN == "rk-pair/1")
        #expect(host.uriSchemes == ["coderight"])
        #expect(host.notPairedMessage == "Computer is not paired.")

        let transport = MeshLinkTransport(host: host)
        #expect(transport.isAvailable)
    }

    @Test func beginPairingMapsMeshLinkErrorToLinkTransportErrorBeforeFFI() async throws {
        let dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("rk-agentmesh-err-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }

        let transport = MeshLinkTransport(host: makeHost(stateDirectory: dir))
        do {
            _ = try await transport.beginPairing(code: "https://example.com/not-a-pairing-code")
            Issue.record("expected LinkTransportError for invalid pairing URI")
        } catch let error as LinkTransportError {
            #expect(error.code == "invalid_uri")
            #expect(!error.retryable)
        }

        // Unstarted cancelPairing is a safe no-op, and resetPairings removes the state directory.
        await transport.cancelPairing(id: "pair-1")
        await transport.resetPairings()
        #expect(!FileManager.default.fileExists(atPath: dir.path))
    }
}
#endif
