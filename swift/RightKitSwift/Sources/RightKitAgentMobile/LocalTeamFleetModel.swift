#if !os(watchOS)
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

    /// The pasted team manifest and the brief peers read, kept in user defaults under the host's keys.
    public var manifestJson: String {
        get { storedManifest }
        set {
            storedManifest = newValue
            defaults.set(newValue, forKey: manifestKey)
        }
    }
    public var sharedBrief: String {
        get { storedBrief }
        set {
            storedBrief = newValue
            defaults.set(newValue, forKey: sharedBriefKey)
        }
    }

    public static let depthRange = 1...32

    private var storedManifest: String
    private var storedBrief: String

    @ObservationIgnored private let engine: LocalAgentEngine
    @ObservationIgnored private let storageDirectory: URL
    @ObservationIgnored private let defaults: UserDefaults
    @ObservationIgnored private let manifestKey: String
    @ObservationIgnored private let sharedBriefKey: String

    public init(
        engine: LocalAgentEngine, manifestKey: String, sharedBriefKey: String,
        defaults: UserDefaults = .standard, storageDirectoryName: String = "PeerFleet"
    ) {
        self.engine = engine
        self.defaults = defaults
        self.manifestKey = manifestKey
        self.sharedBriefKey = sharedBriefKey
        storedManifest = defaults.string(forKey: manifestKey) ?? ""
        storedBrief = defaults.string(forKey: sharedBriefKey) ?? ""
        let root = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
        storageDirectory = root.appendingPathComponent(storageDirectoryName, isDirectory: true)
    }

    public var canImport: Bool { !manifestJson.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }

    /// The inbox and the next prompt belong to the chosen target peer.
    public var canReadInbox: Bool { !targetPeerId.isEmpty }

    public var canDispatch: Bool { !requesterPeerId.isEmpty && !targetPeerId.isEmpty && !task.isEmpty }

    private func bridge() -> LocalTeamFleetBridge {
        LocalTeamFleetBridge(
            configuration: .init(
                storageDir: storageDirectory.path,
                manifestJson: manifestJson,
                sharedContext: sharedBrief.isEmpty ? [:] : ["brief": sharedBrief]
            ),
            engine: engine)
    }

    public func importFleet() async {
        do {
            try FileManager.default.createDirectory(at: storageDirectory, withIntermediateDirectories: true)
            fleet = try await bridge().importFleet()
            inbox = []
            error = nil
            if requesterPeerId.isEmpty { requesterPeerId = fleet?.peerIds.first ?? "" }
            if targetPeerId.isEmpty { targetPeerId = fleet?.peerIds.dropFirst().first ?? "" }
        } catch {
            fleet = nil
            self.error = error.localizedDescription
        }
    }

    public func dispatchAfterUserApproval() async {
        do {
            receipt = try await bridge()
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

    public func refreshInbox() async {
        do {
            inbox = try await bridge().receive(for: targetPeerId)
            error = nil
        } catch {
            inbox = []
            self.error = error.localizedDescription
        }
    }

    public func executeNextPeerTask() async {
        do {
            let bridge = bridge()
            execution = try await bridge.executeNext(for: targetPeerId)
            inbox = try await bridge.receive(for: targetPeerId)
            error = nil
        } catch {
            self.error = error.localizedDescription
        }
    }
}
#endif
