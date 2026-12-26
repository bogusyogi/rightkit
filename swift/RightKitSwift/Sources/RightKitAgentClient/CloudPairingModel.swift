#if !os(watchOS)
import Foundation
import Observation

public struct CloudPairingMessages: Sendable {
    public var invalidEntry: String
    public var invalidLink: String
    public var saveFailed: String

    public init(invalidEntry: String, invalidLink: String, saveFailed: String) {
        self.invalidEntry = invalidEntry
        self.invalidLink = invalidLink
        self.saveFailed = saveFailed
    }
}

public enum CloudPairingOutcome: Sendable {
    case unreachable
    case saveFailed
    case paired(scanned: Bool)
}

/// Pairing with a cloud runtime from a typed or scanned address and token.
@MainActor
@Observable
public final class CloudPairingModel {
    public enum Connectivity: Equatable, Sendable {
        case idle, checking, reachable, unreachable
    }

    public var base = ""
    public var token = ""
    public var label = ""
    public private(set) var connectivity = Connectivity.idle
    public var errorMessage: String?

    public let targetKind: DaemonConfig.TargetKind
    @ObservationIgnored private var scanned = false
    @ObservationIgnored private let messages: CloudPairingMessages
    @ObservationIgnored private let report: @MainActor (CloudPairingOutcome) -> Void

    public init(
        targetKind: DaemonConfig.TargetKind,
        messages: CloudPairingMessages,
        report: @escaping @MainActor (CloudPairingOutcome) -> Void
    ) {
        self.targetKind = targetKind
        self.messages = messages
        self.report = report
    }

    public var trimmedBase: String { base.trimmingCharacters(in: .whitespacesAndNewlines) }
    private var trimmedToken: String { token.trimmingCharacters(in: .whitespacesAndNewlines) }

    public var isCloudBase: Bool {
        DaemonConfig.isValidBase(trimmedBase)
            && DeviceLink.peerID(fromBase: DaemonConfig.normalizeBase(trimmedBase)) == nil
    }

    public var canPair: Bool {
        isCloudBase && !trimmedToken.isEmpty
    }

    private var candidate: DaemonConfig {
        DaemonConfig(base: trimmedBase, token: trimmedToken, label: label, targetKind: targetKind)
    }

    public func checkConnectivity() async {
        connectivity = .checking
        guard let client = DaemonClientFactory.client(for: candidate) else {
            connectivity = .unreachable
            report(.unreachable)
            return
        }
        connectivity = await client.health() ? .reachable : .unreachable
        if connectivity == .unreachable {
            report(.unreachable)
        }
    }

    public func applyScanned(_ url: URL) {
        guard let config = DaemonConfig.fromCloudPairingURL(url) else {
            errorMessage = messages.invalidLink
            return
        }
        base = config.base
        token = config.token
        label = config.label
        scanned = true
        connectivity = .idle
        errorMessage = nil
    }

    /// The typed config, or nil with `errorMessage` set.
    public func manualConfig() -> DaemonConfig? {
        guard canPair else {
            errorMessage = messages.invalidEntry
            return nil
        }
        return candidate
    }

    /// A caller that takes the config keeps it; otherwise `save` stores it. False when saving failed.
    public func complete(
        _ config: DaemonConfig,
        onPaired: ((DaemonConfig) -> Void)?,
        save: @escaping @MainActor (DaemonConfig) -> Bool
    ) -> Bool {
        if let onPaired {
            onPaired(config)
            return finish(config, save: nil)
        }
        return finish(config, save: save)
    }

    /// `save` is nil when the caller keeps the config itself.
    public func finish(_ config: DaemonConfig, save: (@MainActor (DaemonConfig) -> Bool)?) -> Bool {
        if let save, !save(config) {
            report(.saveFailed)
            errorMessage = messages.saveFailed
            return false
        }
        report(.paired(scanned: scanned))
        return true
    }
}

extension CloudPairingModel {
    public var canCheckConnectivity: Bool { canPair && connectivity != .checking }
}
#endif
