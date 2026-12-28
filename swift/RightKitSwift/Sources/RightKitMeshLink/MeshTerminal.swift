import Foundation
import CRightKitMeshFFI

/// What the mesh library needs to reach a paired computer's SSH server and open a terminal on it.
public struct MeshTerminalRequest: Encodable, Sendable {
    public var peer: String
    public var alpn: String
    public var user: String
    public var hostKey: String
    /// `unix` or `windows`.
    public var host: String
    /// `new`, `resume` or `shell`.
    public var mode: String
    public var session: String
    public var cols: UInt16
    public var rows: UInt16

    public init(peer: String, alpn: String, user: String = "", hostKey: String = "", host: String = "unix",
                mode: String = "", session: String = "", cols: UInt16 = 80, rows: UInt16 = 24) {
        self.peer = peer
        self.alpn = alpn
        self.user = user
        self.hostKey = hostKey
        self.host = host
        self.mode = mode
        self.session = session
        self.cols = cols
        self.rows = rows
    }
}

public enum MeshTerminalEvent: Sendable {
    case output(Data)
    /// The library's state word: `connected`, `reattaching`, `session_gone`, `unreachable`,
    /// `host_key_changed`, `refused` or `closed`.
    case state(String)
    case timeout
    case end
}

private struct TerminalReply: Decodable, Sendable {
    let ok: Bool
    let code: String?
    let message: String?
    let retryable: Bool?
    let publicKey: String?
    let hostKey: String?
    let fingerprint: String?
    let sessions: [String]?
    let terminalId: UInt64?
    let event: String?
    let state: String?
}

/// The blocking `rkmesh_term_*` calls. Run them off the cooperative pool.
private enum TerminalNative {
    static func reply(_ pointer: UnsafeMutablePointer<CChar>?) throws -> TerminalReply {
        guard let pointer else {
            throw MeshLinkError(code: "internal", message: "The mesh library sent no answer.", retryable: false)
        }
        defer { rkmesh_free_string(pointer) }
        let reply = try JSONDecoder().decode(TerminalReply.self, from: Data(String(cString: pointer).utf8))
        if !reply.ok {
            throw MeshLinkError(code: reply.code ?? "internal", message: reply.message ?? "The terminal call failed.",
                                retryable: reply.retryable ?? false)
        }
        return reply
    }

    static func run(on queue: DispatchQueue, _ work: @escaping @Sendable () -> UnsafeMutablePointer<CChar>?) async throws -> TerminalReply {
        try await withCheckedThrowingContinuation { continuation in
            queue.async {
                continuation.resume(with: Result { try reply(work()) })
            }
        }
    }

    static func json(_ request: MeshTerminalRequest) throws -> String {
        String(decoding: try JSONEncoder().encode(request), as: UTF8.self)
    }

    static func withSeed<T>(_ seed: Data, _ body: (UnsafePointer<UInt8>?) -> T) -> T {
        seed.withUnsafeBytes { body($0.count == 32 ? $0.bindMemory(to: UInt8.self).baseAddress : nil) }
    }
}

/// One open terminal in the mesh library. Calls on it run in order.
public final class MeshTerminalHandle: Sendable {
    private let id: UInt64
    private let writes = DispatchQueue(label: "rightkit.mesh.terminal.write")
    private let reads = DispatchQueue(label: "rightkit.mesh.terminal.read")

    fileprivate init(id: UInt64) { self.id = id }

    /// Waits up to `timeout` milliseconds for the next event.
    public func next(timeout: UInt32 = 500) async throws -> MeshTerminalEvent {
        let id = id
        return try await withCheckedThrowingContinuation { continuation in
            reads.async {
                continuation.resume(with: Result {
                    var out: UnsafeMutablePointer<UInt8>?
                    var length = 0
                    let status = rkmesh_term_next(id, timeout, &out, &length)
                    var body = Data()
                    if let out {
                        body = Data(bytes: out, count: length)
                        rkmesh_free_bytes(out, length)
                    }
                    let reply = try TerminalNative.reply(status)
                    switch reply.event {
                    case "output": return .output(body)
                    case "state": return .state(reply.state ?? "closed")
                    case "timeout": return .timeout
                    default: return .end
                    }
                })
            }
        }
    }

    public func input(_ data: Data) async throws {
        let id = id
        _ = try await TerminalNative.run(on: writes) {
            data.withUnsafeBytes { rkmesh_term_input(id, $0.bindMemory(to: UInt8.self).baseAddress, $0.count) }
        }
    }

    public func resize(cols: UInt16, rows: UInt16) {
        let id = id
        writes.async { rkmesh_free_string(rkmesh_term_resize(id, cols, rows)) }
    }

    public func close() {
        let id = id
        writes.async { rkmesh_free_string(rkmesh_term_close(id)) }
    }
}

extension MeshLink {
    /// The OpenSSH public key line of a 32-byte Ed25519 seed.
    public func terminalPublicKey(seed: Data) async throws -> String {
        let reply = try await TerminalNative.run(on: .global(qos: .userInitiated)) {
            TerminalNative.withSeed(seed) { rkmesh_term_public_key($0) }
        }
        return reply.publicKey ?? ""
    }

    /// The host key the computer presents, to be shown to the owner before it is trusted.
    public func terminalHostKey(_ request: MeshTerminalRequest) async throws -> (key: String, fingerprint: String) {
        try await start()
        let json = try TerminalNative.json(request)
        let reply = try await TerminalNative.run(on: .global(qos: .userInitiated)) {
            json.withCString { rkmesh_term_host_key($0) }
        }
        return (reply.hostKey ?? "", reply.fingerprint ?? "")
    }

    public func terminalSessions(_ request: MeshTerminalRequest, seed: Data) async throws -> [String] {
        try await start()
        let json = try TerminalNative.json(request)
        let reply = try await TerminalNative.run(on: .global(qos: .userInitiated)) {
            json.withCString { json in TerminalNative.withSeed(seed) { rkmesh_term_sessions(json, $0) } }
        }
        return reply.sessions ?? []
    }

    public func openTerminal(_ request: MeshTerminalRequest, seed: Data) async throws -> MeshTerminalHandle {
        try await start()
        let json = try TerminalNative.json(request)
        let reply = try await TerminalNative.run(on: .global(qos: .userInitiated)) {
            json.withCString { json in TerminalNative.withSeed(seed) { rkmesh_term_open(json, $0) } }
        }
        guard let id = reply.terminalId else {
            throw MeshLinkError(code: "internal", message: "The terminal did not open.", retryable: true)
        }
        return MeshTerminalHandle(id: id)
    }
}
