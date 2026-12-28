import Foundation

public enum RemoteTerminalState: Equatable, Sendable {
    case connected, reattaching, sessionGone, unreachable, hostKeyChanged, refused, closed

    public var label: String {
        switch self {
        case .connected: "Connected"
        case .reattaching: "Reattaching"
        case .sessionGone: "Session gone"
        case .unreachable: "Unreachable"
        case .hostKeyChanged: "Host key changed"
        case .refused: "Refused"
        case .closed: "Closed"
        }
    }

    /// Nothing more will arrive on this terminal.
    public var isOver: Bool {
        switch self {
        case .sessionGone, .hostKeyChanged, .refused, .closed: true
        case .connected, .reattaching, .unreachable: false
        }
    }
}

/// What to open. Nothing is opened that the owner did not pick.
public enum RemoteTerminalOpen: Equatable, Sendable {
    case newSession(String)
    case resumeSession(String)
}

public struct RemoteTerminalHostKey: Equatable, Sendable, Codable {
    /// The OpenSSH public key line.
    public let key: String
    public let fingerprint: String

    public init(key: String, fingerprint: String) {
        self.key = key
        self.fingerprint = fingerprint
    }
}

public struct RemoteTerminalFailure: Error, LocalizedError, Equatable, Sendable {
    public let state: RemoteTerminalState
    public let message: String
    public var errorDescription: String? { message }

    public init(state: RemoteTerminalState, message: String) {
        self.state = state
        self.message = message
    }
}

public enum RemoteTerminalEvent: Sendable {
    case output(Data)
    case state(RemoteTerminalState)
}

/// One open terminal.
@MainActor
public protocol RemoteTerminalChannel: AnyObject {
    /// The stream ends when the terminal is over.
    func events() -> AsyncStream<RemoteTerminalEvent>
    /// Refused while not connected, so nothing is replayed after a reattach.
    func send(_ data: Data) async throws
    func resize(cols: Int, rows: Int)
    func close()
}

/// The way to one computer.
@MainActor
public protocol RemoteTerminalTransport: AnyObject {
    /// False for a Windows computer: plain shells only.
    var supportsSessions: Bool { get }
    var userName: String { get set }
    var trustedHostKey: RemoteTerminalHostKey? { get }
    /// The phone's public key, which the computer must list in `authorized_keys`.
    func publicKey() async throws -> String
    /// The key the computer presents now. Not trusted until `trust` is called.
    func presentedHostKey() async throws -> RemoteTerminalHostKey
    func trust(_ key: RemoteTerminalHostKey) throws
    func forgetHostKey() throws
    func sessions() async throws -> [String]
    func open(_ what: RemoteTerminalOpen, cols: Int, rows: Int) async throws -> any RemoteTerminalChannel
}
