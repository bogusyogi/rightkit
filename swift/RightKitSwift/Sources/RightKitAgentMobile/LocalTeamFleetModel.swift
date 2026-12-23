import Foundation
import Observation

/// One imported peer fleet on this device: import, approved dispatch, inbox and next peer prompt.
@MainActor
@Observable
public final class LocalTeamFleetModel {
    public private(set) var fleet: LocalTeamFleetBridge.Summary?
    public private(set) var inbox: [LocalTeamFleetBridge.ReceivedTask] = []
    public private(set) var error: String?
    public private(set) var receipt: LocalTeamFleetBridge.DispatchReceipt?
    public private(set) var execution: LocalTeamFleetBridge.ExecutionResult?
    public var requesterPeerId = ""
    public var targetPeerId = ""
    public var task = ""
    public var depth = 1

    public static let depthRange = 1...32

    @ObservationIgnored private let engine: LocalAgentEngine
    @ObservationIgnored private let storageDirectory: URL

    public init(engine: LocalAgentEngine, storageDirectoryName: String = "PeerFleet") {
        self.engine = engine
        let root = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
        storageDirectory = root.appendingPathComponent(storageDirectoryName, isDirectory: true)
    }

    public var canDispatch: Bool { !requesterPeerId.isEmpty && !targetPeerId.isEmpty && !task.isEmpty }

    private func bridge(manifestJson: String, sharedBrief: String) -> LocalTeamFleetBridge {
        LocalTeamFleetBridge(
            configuration: .init(
                storageDir: storageDirectory.path,
                manifestJson: manifestJson,
                sharedContext: sharedBrief.isEmpty ? [:] : ["brief": sharedBrief]
            ),
            engine: engine)
    }

    public func importFleet(manifestJson: String, sharedBrief: String) async {
        do {
            try FileManager.default.createDirectory(at: storageDirectory, withIntermediateDirectories: true)
            fleet = try await bridge(manifestJson: manifestJson, sharedBrief: sharedBrief).importFleet()
            inbox = []
            error = nil
            if requesterPeerId.isEmpty { requesterPeerId = fleet?.peerIds.first ?? "" }
            if targetPeerId.isEmpty { targetPeerId = fleet?.peerIds.dropFirst().first ?? "" }
        } catch {
            fleet = nil
            self.error = error.localizedDescription
        }
    }

    public func dispatchAfterUserApproval(manifestJson: String, sharedBrief: String) async {
        do {
            receipt = try await bridge(manifestJson: manifestJson, sharedBrief: sharedBrief)
                .dispatchAfterUserApproval(
                    requesterPeerId: requesterPeerId,
                    targetPeerId: targetPeerId,
                    task: task,
                    depth: UInt8(depth)
                )
            task = ""
            execution = nil
            error = nil
        } catch {
            self.error = error.localizedDescription
        }
    }

    public func refreshInbox(manifestJson: String, sharedBrief: String) async {
        do {
            inbox = try await bridge(manifestJson: manifestJson, sharedBrief: sharedBrief).receive(for: targetPeerId)
            error = nil
        } catch {
            inbox = []
            self.error = error.localizedDescription
        }
    }

    public func executeNextPeerTask(manifestJson: String, sharedBrief: String) async {
        do {
            let bridge = bridge(manifestJson: manifestJson, sharedBrief: sharedBrief)
            execution = try await bridge.executeNext(for: targetPeerId)
            inbox = try await bridge.receive(for: targetPeerId)
            error = nil
        } catch {
            self.error = error.localizedDescription
        }
    }
}
