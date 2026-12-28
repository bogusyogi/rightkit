#if os(iOS)
import CryptoKit
import Foundation
import RightKitCredentials
import RightKitMeshLink

/// SSH through the mesh tunnel to an enrolled computer. The private key is made on this phone and
/// stays in its Keychain; the accepted host key and user name are kept there per computer.
@MainActor
public final class MeshRemoteTerminalTransport: RemoteTerminalTransport {
    private static let seedAccount = "terminal-key-v1"

    private let link: @Sendable () async -> MeshLink
    private let peerID: String
    private let alpn: String
    private let windows: Bool
    private let keychainService: String

    public init(peerID: String, windows: Bool, sshALPN: String, keychainService: String,
                link: @escaping @Sendable () async -> MeshLink) {
        self.peerID = peerID
        self.windows = windows
        self.alpn = sshALPN
        self.keychainService = keychainService
        self.link = link
    }

    public var supportsSessions: Bool { true }

    public var userName: String {
        get { read("terminal-user-\(peerID)").map { String(decoding: $0, as: UTF8.self) } ?? "" }
        set { try? store().set("terminal-user-\(peerID)", Data(newValue.utf8)) }
    }

    public var trustedHostKey: RemoteTerminalHostKey? {
        read("terminal-host-\(peerID)").flatMap { try? JSONDecoder().decode(RemoteTerminalHostKey.self, from: $0) }
    }

    public func trust(_ key: RemoteTerminalHostKey) throws {
        try store().set("terminal-host-\(peerID)", try JSONEncoder().encode(key))
    }

    public func forgetHostKey() throws {
        _ = try store().delete("terminal-host-\(peerID)")
    }

    public func publicKey() async throws -> String {
        let seed = try seed()
        return try await mapped { try await $0.terminalPublicKey(seed: seed) }
    }

    public func presentedHostKey() async throws -> RemoteTerminalHostKey {
        let request = request()
        let found = try await mapped { try await $0.terminalHostKey(request) }
        return RemoteTerminalHostKey(key: found.key, fingerprint: found.fingerprint)
    }

    public func sessions() async throws -> [String] {
        let request = request(), seed = try seed()
        return try await mapped { try await $0.terminalSessions(request, seed: seed) }
    }

    public func open(_ what: RemoteTerminalOpen, cols: Int, rows: Int) async throws -> any RemoteTerminalChannel {
        var request = request()
        switch what {
        case .newSession(let name): request.mode = "new"; request.session = name
        case .resumeSession(let name): request.mode = "resume"; request.session = name
        }
        request.cols = UInt16(clamping: cols)
        request.rows = UInt16(clamping: rows)
        let seed = try seed(), ready = request
        let handle = try await mapped { try await $0.openTerminal(ready, seed: seed) }
        return MeshRemoteTerminalChannel(handle: handle)
    }

    private func request() -> MeshTerminalRequest {
        MeshTerminalRequest(peer: peerID, alpn: alpn, user: userName, hostKey: trustedHostKey?.key ?? "",
                            host: windows ? "windows" : "unix")
    }

    private func mapped<T: Sendable>(_ call: (MeshLink) async throws -> T) async throws -> T {
        let mesh = await link()
        do {
            return try await call(mesh)
        } catch let error as MeshLinkError {
            throw Self.failure(error)
        }
    }

    static func failure(_ error: MeshLinkError) -> RemoteTerminalFailure {
        let state: RemoteTerminalState = switch error.code {
        case "session_gone": .sessionGone
        case "host_key_changed": .hostKeyChanged
        case "unreachable", "connect", "timeout", "offline": .unreachable
        case "closed": .closed
        default: .refused
        }
        return RemoteTerminalFailure(state: state, message: error.message)
    }

    private func store() throws -> SecretsStore {
        try SecretsStore(namespace: keychainService, guardMode: .deny)
    }

    private func read(_ account: String) -> Data? {
        (try? store().get(account)) ?? nil
    }

    /// An unreadable Keychain is an error: it must not mint a new key over the enrolled one.
    private func seed() throws -> Data {
        let store = try store()
        if let data = try store.get(Self.seedAccount) { return data }
        let made = Curve25519.Signing.PrivateKey().rawRepresentation
        if try store.setIfAbsent(Self.seedAccount, made) { return made }
        guard let data = try store.get(Self.seedAccount) else {
            throw RemoteTerminalFailure(state: .refused, message: "The phone's terminal key could not be stored.")
        }
        return data
    }
}

@MainActor
private final class MeshRemoteTerminalChannel: RemoteTerminalChannel {
    private let handle: MeshTerminalHandle

    init(handle: MeshTerminalHandle) { self.handle = handle }

    func events() -> AsyncStream<RemoteTerminalEvent> {
        let handle = handle
        return AsyncStream { continuation in
            let task = Task {
                while !Task.isCancelled {
                    guard let event = try? await handle.next() else { break }
                    switch event {
                    case .output(let data): continuation.yield(.output(data))
                    case .state(let word): continuation.yield(.state(Self.state(word)))
                    case .timeout: continue
                    case .end:
                        continuation.finish()
                        return
                    }
                }
                continuation.finish()
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    private nonisolated static func state(_ word: String) -> RemoteTerminalState {
        switch word {
        case "connected": .connected
        case "reattaching": .reattaching
        case "session_gone": .sessionGone
        case "unreachable": .unreachable
        case "host_key_changed": .hostKeyChanged
        case "refused": .refused
        default: .closed
        }
    }

    func send(_ data: Data) async throws { try await handle.input(data) }

    func resize(cols: Int, rows: Int) {
        handle.resize(cols: UInt16(clamping: cols), rows: UInt16(clamping: rows))
    }

    func close() { handle.close() }
}
#endif
