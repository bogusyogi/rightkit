#if !os(watchOS)
import Foundation
import Observation
import RightKitAgentClient

public protocol DaemonPersisting: Sendable {
    func loadDaemons() throws -> [DaemonConfig]
    func saveDaemons(_ daemons: [DaemonConfig]) throws
    func loadActiveBase() throws -> String?
    func saveActiveBase(_ base: String?) throws
}

extension DaemonKeychainStore: DaemonPersisting {}

extension DaemonPersisting {
    /// The pairings a wake push registers with and opens. A store that cannot be read names none, so no
    /// computer is contacted.
    func wakeComputers() -> [DaemonConfig] { (try? loadDaemons()) ?? [] }

    func wakeActiveBase() -> String? { try? loadActiveBase() }
}

/// The paired runtimes and the active one. A change is published only after it is saved; a failed save
/// restores what was stored before.
@MainActor
@Observable
public final class DaemonStore {
    public var daemons: [DaemonConfig]
    public var active: DaemonConfig?
    public private(set) var persistenceError: String?

    private let persistence: any DaemonPersisting

    public init(persistence: any DaemonPersisting) {
        self.persistence = persistence
        persistenceError = nil
        let loaded: [DaemonConfig]
        do {
            loaded = try persistence.loadDaemons()
        } catch {
            loaded = []
            persistenceError = error.localizedDescription
        }
        daemons = loaded
        do {
            if let base = try persistence.loadActiveBase(), let match = loaded.first(where: { $0.base == base }) {
                active = match
            } else {
                active = loaded.first
            }
        } catch {
            persistenceError = error.localizedDescription
            active = loaded.first
        }
    }

    @discardableResult
    public func add(_ config: DaemonConfig) -> Bool {
        var nextDaemons = daemons
        if let index = nextDaemons.firstIndex(where: { $0.base == config.base }) {
            nextDaemons[index] = config
        } else {
            nextDaemons.append(config)
        }
        return commit(daemons: nextDaemons, active: config)
    }

    @discardableResult
    public func remove(_ config: DaemonConfig) -> Bool {
        let nextDaemons = daemons.filter { $0.base != config.base }
        let nextActive = active?.base == config.base ? nextDaemons.first : active
        return commit(daemons: nextDaemons, active: nextActive)
    }

    /// Unpairs each device link before forgetting it. A runtime whose unpair fails is kept and reported.
    public func remove(
        _ doomed: [DaemonConfig],
        unpair: @MainActor (String) async throws -> Void,
        unpairFailed: @MainActor (any Error) -> Void
    ) async {
        for config in doomed {
            if let peerID = config.linkPeerID {
                do {
                    try await unpair(peerID)
                } catch {
                    unpairFailed(error)
                    continue
                }
            }
            remove(config)
        }
    }

    @discardableResult
    public func setActive(_ config: DaemonConfig?) -> Bool {
        commit(daemons: daemons, active: config)
    }

    private func commit(daemons nextDaemons: [DaemonConfig], active nextActive: DaemonConfig?) -> Bool {
        let previousDaemons = daemons
        let previousActive = active
        do {
            try persistence.saveDaemons(nextDaemons)
            try persistence.saveActiveBase(nextActive?.base)
            daemons = nextDaemons
            active = nextActive
            persistenceError = nil
            return true
        } catch {
            try? persistence.saveDaemons(previousDaemons)
            try? persistence.saveActiveBase(previousActive?.base)
            persistenceError = error.localizedDescription
            return false
        }
    }

    /// The paired runtimes of one kind, in pairing order.
    public func configs(of kind: DaemonConfig.TargetKind) -> [DaemonConfig] {
        daemons.filter { $0.targetKind == kind }
    }

    /// The active runtime when it is of this kind, else the first paired one that is.
    public func preferred(_ kind: DaemonConfig.TargetKind) -> DaemonConfig? {
        if let active, active.targetKind == kind { return active }
        return daemons.first { $0.targetKind == kind }
    }

    /// Switches to the runtime paired under this device-link peer; nothing when unknown or already active.
    public func activate(linkPeerID: String?) {
        guard let linkPeerID,
              let match = daemons.first(where: { $0.linkPeerID == linkPeerID }),
              match.base != active?.base
        else { return }
        setActive(match)
    }

    public func client() -> (any DaemonClienting)? {
        guard let active else { return nil }
        return DaemonClientFactory.client(for: active)
    }
}

extension DaemonStore {
    public func isActive(_ config: DaemonConfig) -> Bool { active?.base == config.base }
}
#endif
