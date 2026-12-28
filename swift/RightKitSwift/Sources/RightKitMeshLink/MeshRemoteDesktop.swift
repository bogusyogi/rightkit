import CRightKitMeshFFI
import Foundation
import RightKitRemoteDesktopViewer

/// The viewer's connection to one paired computer, run by the session engine in the mesh library.
@MainActor
public final class MeshRemoteDesktopTransport: RemoteDesktopTransport {
    private let peer: String
    private let alpn: String
    private var session: MeshDesktopSession?

    public init(peer: String, alpn: String) {
        self.peer = peer
        self.alpn = alpn
    }

    public func start() -> AsyncStream<RemoteDesktopEvent> {
        let session = MeshDesktopSession()
        self.session = session
        return AsyncStream { continuation in
            session.run(peer: peer, alpn: alpn, into: continuation)
        }
    }

    public func requestControl() { session?.command(["kind": "requestControl"]) }

    public func releaseControl() { session?.command(["kind": "releaseControl"]) }

    public func send(_ input: RemoteDesktopInput) {
        switch input {
        case let .pointer(x, y):
            session?.command(["kind": "pointer", "x": x, "y": y])
        case let .button(button, down, x, y):
            session?.command(["kind": "button", "right": button == .right, "down": down, "x": x, "y": y])
        case let .scroll(x, y, dx, dy):
            session?.command(["kind": "scroll", "x": x, "y": y, "dx": dx, "dy": dy])
        case let .key(key, down):
            session?.command(["kind": "key", "key": Int(key), "down": down])
        }
    }

    /// The engine asks for a keyframe when pictures are missing; this is for a decoder that lost its own.
    public func requestKeyframe() { session?.command(["kind": "requestKeyframe"]) }

    /// The engine acknowledges each layout as it arrives.
    public func confirmGeometry(_ geometry: UInt32) {}

    public func stop() {
        session?.command(["kind": "stop"])
        session = nil
    }
}

private struct MeshDesktopReply: Decodable {
    let ok: Bool
    let code: String?
    let message: String?
    let desktopId: UInt64?
    let event: String?
    let path: String?
    let granted: Bool?
    let reason: String?
    let geometry: UInt32?

    init(_ pointer: UnsafeMutablePointer<CChar>?) throws {
        guard let pointer else {
            throw MeshLinkError(code: "internal", message: "The mesh library sent no answer.", retryable: false)
        }
        defer { rkmesh_free_string(pointer) }
        self = try JSONDecoder().decode(MeshDesktopReply.self, from: Data(String(cString: pointer).utf8))
        if !ok {
            throw MeshLinkError(code: code ?? "internal", message: message ?? "The desktop call failed.", retryable: false)
        }
    }
}

/// One session in the library. Its id and the stop request are guarded by `lock`.
private final class MeshDesktopSession: @unchecked Sendable {
    private let lock = NSLock()
    private let reads = DispatchQueue(label: "rightkit.mesh.desktop.read")
    private let writes = DispatchQueue(label: "rightkit.mesh.desktop.write")
    private var id: UInt64?
    private var stopRequested = false

    func command(_ values: [String: Any]) {
        guard let data = try? JSONSerialization.data(withJSONObject: values) else { return }
        let text = String(decoding: data, as: UTF8.self)
        lock.lock()
        if values["kind"] as? String == "stop" { stopRequested = true }
        let id = id
        lock.unlock()
        guard let id else { return }
        writes.async { text.withCString { rkmesh_free_string(rkmesh_desk_command(id, $0)) } }
    }

    func run(peer: String, alpn: String, into continuation: AsyncStream<RemoteDesktopEvent>.Continuation) {
        reads.async { [self] in
            defer { continuation.finish() }
            do {
                let started = try MeshDesktopReply(peer.withCString { peer in
                    alpn.withCString { rkmesh_desk_start(peer, $0) }
                })
                guard let opened = started.desktopId else { return }
                lock.lock()
                id = opened
                let stopNow = stopRequested
                lock.unlock()
                if stopNow { command(["kind": "stop"]) }
                while try read(opened, into: continuation) {}
            } catch {
                continuation.yield(.stopped(reason: (error as? MeshLinkError)?.message))
            }
        }
    }

    private func read(_ id: UInt64, into continuation: AsyncStream<RemoteDesktopEvent>.Continuation) throws -> Bool {
        var out: UnsafeMutablePointer<UInt8>?
        var length = 0
        let status = rkmesh_desk_next(id, 500, &out, &length)
        var body = Data()
        if let out {
            body = Data(bytes: out, count: length)
            rkmesh_free_bytes(out, length)
        }
        let reply = try MeshDesktopReply(status)
        switch reply.event {
        case "frame":
            continuation.yield(body.isEmpty ? .unchanged : .frame(RemoteDesktopFrame(data: body, geometry: reply.geometry ?? 0)))
        case "path":
            let path: RemoteDesktopPath = switch reply.path {
            case "direct": .direct
            case "relayed": .relayed
            default: .reconnecting
            }
            continuation.yield(.path(path))
        case "control":
            continuation.yield(.control(reply.granted ?? false))
        case "stopped":
            continuation.yield(.stopped(reason: reply.reason))
            return false
        default:
            break
        }
        return true
    }
}
