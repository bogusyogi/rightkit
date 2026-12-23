#if os(iOS)
import Foundation
import RightKitAgentClient
import RightKitMeshLink
import UIKit

public struct MeshLinkTransportHost: Sendable {
    public var stateDirectory: URL
    public var keychainService: String
    public var sessionALPN: String
    public var pairingALPN: String
    public var uriSchemes: [String]
    public var notPairedMessage: String

    public init(
        stateDirectory: URL,
        keychainService: String,
        sessionALPN: String,
        pairingALPN: String,
        uriSchemes: [String],
        notPairedMessage: String
    ) {
        self.stateDirectory = stateDirectory
        self.keychainService = keychainService
        self.sessionALPN = sessionALPN
        self.pairingALPN = pairingALPN
        self.uriSchemes = uriSchemes
        self.notPairedMessage = notPairedMessage
    }
}

private actor MeshLinkHolder {
    private var link: MeshLink?
    private let host: MeshLinkTransportHost

    init(host: MeshLinkTransportHost) {
        self.host = host
    }

    func get() async -> MeshLink {
        if let link { return link }
        let name = await MainActor.run { UIDevice.current.name }
        let created = MeshLink(
            stateDirectory: host.stateDirectory,
            relayURL: nil,
            deviceName: name,
            keychainService: host.keychainService,
            pairingALPN: host.pairingALPN,
            uriSchemes: host.uriSchemes
        )
        link = created
        return created
    }

    func stopAndForget() async {
        if let link { await link.stop() }
        link = nil
    }
}

/// The agent client's link transport over the device mesh.
public struct MeshLinkTransport: LinkTransport {
    private let holder: MeshLinkHolder
    private let host: MeshLinkTransportHost

    public init(host: MeshLinkTransportHost) {
        self.host = host
        holder = MeshLinkHolder(host: host)
    }

    public var isAvailable: Bool { true }

    public func peers() async throws -> [LinkPeer] {
        let link = await holder.get()
        do {
            return try await link.peers().map { LinkPeer(id: $0.id, name: $0.name, platform: $0.platform) }
        } catch {
            throw Self.map(error)
        }
    }

    public func beginPairing(code: String) async throws -> LinkPairingPrompt {
        let link = await holder.get()
        do {
            let prompt = try await link.beginPairing(uri: code)
            return LinkPairingPrompt(
                id: prompt.id,
                hostName: prompt.hostName,
                hostDeviceID: prompt.hostDeviceID,
                fingerprint: prompt.fingerprint,
                expiresAt: prompt.expiresAt,
                autoJoin: prompt.autoJoin
            )
        } catch {
            throw Self.map(error)
        }
    }

    public func completePairing(id: String, code: String) async throws -> LinkPeer {
        let link = await holder.get()
        do {
            let peer = try await link.completePairing(id: id, code: code)
            return LinkPeer(id: peer.id, name: peer.name, platform: peer.platform)
        } catch {
            throw Self.map(error)
        }
    }

    public func cancelPairing(id: String) async {
        let link = await holder.get()
        await link.cancelPairing(id: id)
    }

    public func unpair(peerID: String) async throws {
        let link = await holder.get()
        do {
            guard let peer = try await link.peers().first(where: { $0.id == peerID }) else { return }
            try await link.unpair(peer)
        } catch {
            throw Self.map(error)
        }
    }

    public func resetPairings() async {
        await holder.stopAndForget()
        try? FileManager.default.removeItem(at: host.stateDirectory)
    }

    public func request(peerID: String, body: Data, timeout: TimeInterval) async throws -> Data {
        let link = await holder.get()
        do {
            guard let peer = try await link.peers().first(where: { $0.id == peerID }) else {
                throw LinkTransportError(code: "not_paired", message: host.notPairedMessage, retryable: false)
            }
            return try await link.request(peer: peer, alpn: host.sessionALPN, body: body, timeout: timeout)
        } catch {
            throw Self.map(error)
        }
    }

    public func stream(peerID: String, open: @escaping @Sendable () async -> Data) -> AsyncThrowingStream<Data, Error> {
        let holder = holder
        let host = host
        return AsyncThrowingStream { continuation in
            let task = Task {
                do {
                    let link = await holder.get()
                    guard let peer = try await link.peers().first(where: { $0.id == peerID }) else {
                        throw LinkTransportError(code: "not_paired", message: host.notPairedMessage, retryable: false)
                    }
                    for try await frame in link.stream(peer: peer, alpn: host.sessionALPN, reconnect: false, open: open) {
                        continuation.yield(frame)
                    }
                    continuation.finish()
                } catch {
                    continuation.finish(throwing: Self.map(error))
                }
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    public func pathState(peerID: String) -> AsyncStream<LinkPathState> {
        let holder = holder
        return AsyncStream { continuation in
            let task = Task {
                let link = await holder.get()
                guard let peer = try? await link.peers().first(where: { $0.id == peerID }) else {
                    continuation.yield(.offline)
                    continuation.finish()
                    return
                }
                for await state in link.peerState(peer) {
                    continuation.yield(LinkPathState(rawValue: state.rawValue) ?? .offline)
                }
                continuation.finish()
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    private static func map(_ error: Error) -> Error {
        if error is CancellationError { return error }
        if let known = error as? LinkTransportError { return known }
        if let link = error as? MeshLinkError {
            return LinkTransportError(code: link.code, message: link.message, retryable: link.retryable)
        }
        return LinkTransportError(code: "link", message: error.localizedDescription, retryable: true)
    }
}
#endif
