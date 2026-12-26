#if !os(watchOS)
import Foundation

public struct LinkPeer: Sendable, Hashable, Identifiable {
    public let id: String
    public let name: String
    public let platform: String

    public init(id: String, name: String, platform: String) {
        self.id = id
        self.name = name
        self.platform = platform
    }
}

public struct LinkPairingPrompt: Sendable, Hashable, Identifiable {
    public let id: String
    public let hostName: String
    public let hostDeviceID: String
    public let fingerprint: String
    public let expiresAt: Date
    public let autoJoin: Bool

    public init(id: String, hostName: String, hostDeviceID: String, fingerprint: String, expiresAt: Date, autoJoin: Bool) {
        self.id = id
        self.hostName = hostName
        self.hostDeviceID = hostDeviceID
        self.fingerprint = fingerprint
        self.expiresAt = expiresAt
        self.autoJoin = autoJoin
    }
}

public enum LinkPathState: String, Sendable, Equatable {
    case connecting
    case direct
    case relayed
    case offline

    public var isLive: Bool { self == .direct || self == .relayed }
}

public struct LinkTransportError: Error, LocalizedError, Equatable, Sendable {
    public let code: String
    public let message: String
    public let retryable: Bool

    public var errorDescription: String? { message }

    public static var notInBuild: LinkTransportError {
        LinkTransportError(code: "not_in_build", message: AgentClient.configuration.text.linkNotInBuild, retryable: false)
    }

    public var daemonError: DaemonError {
        if code == "not_paired" { return .http(status: 403, body: code) }
        return .transport(message)
    }

    public init(code: String, message: String, retryable: Bool) {
        self.code = code
        self.message = message
        self.retryable = retryable
    }
}

public protocol LinkTransport: Sendable {
    var isAvailable: Bool { get }
    func peers() async throws -> [LinkPeer]
    func beginPairing(code: String) async throws -> LinkPairingPrompt
    func completePairing(id: String, code: String) async throws -> LinkPeer
    func cancelPairing(id: String) async
    func unpair(peerID: String) async throws
    func resetPairings() async
    func request(peerID: String, body: Data, timeout: TimeInterval) async throws -> Data
    func stream(peerID: String, open: @escaping @Sendable () async -> Data) -> AsyncThrowingStream<Data, Error>
    func pathState(peerID: String) -> AsyncStream<LinkPathState>
}

public enum DeviceLink {
    public static var transport: any LinkTransport { AgentClient.configuration.transport }

    public static var isEnabled: Bool { AgentClient.configuration.deviceLinkEnabled }

    public static func peerBase(_ peerID: String) -> String {
        "\(LinkWire.peerScheme)://\(peerID)"
    }

    public static func peerID(fromBase base: String) -> String? {
        let prefix = "\(LinkWire.peerScheme)://"
        guard base.hasPrefix(prefix) else { return nil }
        let id = String(base.dropFirst(prefix.count))
        return id.isEmpty ? nil : id
    }
}

public struct UnavailableLinkTransport: LinkTransport {
    public init() {}

    public var isAvailable: Bool { false }

    public func peers() async throws -> [LinkPeer] { [] }

    public func beginPairing(code: String) async throws -> LinkPairingPrompt { throw LinkTransportError.notInBuild }

    public func completePairing(id: String, code: String) async throws -> LinkPeer { throw LinkTransportError.notInBuild }

    public func cancelPairing(id: String) async {}

    public func unpair(peerID: String) async throws {}

    public func resetPairings() async {}

    public func request(peerID: String, body: Data, timeout: TimeInterval) async throws -> Data {
        throw LinkTransportError.notInBuild
    }

    public func stream(peerID: String, open: @escaping @Sendable () async -> Data) -> AsyncThrowingStream<Data, Error> {
        AsyncThrowingStream { $0.finish(throwing: LinkTransportError.notInBuild) }
    }

    public func pathState(peerID: String) -> AsyncStream<LinkPathState> {
        AsyncStream { continuation in
            continuation.yield(.offline)
            continuation.finish()
        }
    }
}
#endif
