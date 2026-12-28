import Foundation

/// The route the session is on right now, always shown to the owner.
public enum RemoteDesktopPath: Equatable, Sendable {
    case connecting, direct, relayed, reconnecting, stopped

    public var label: String {
        switch self {
        case .connecting: "Connecting"
        case .direct: "Direct"
        case .relayed: "Relayed"
        case .reconnecting: "Reconnecting"
        case .stopped: "Stopped"
        }
    }

    public var carriesPicture: Bool { self == .direct || self == .relayed }
}

/// One H.264 access unit in Annex B form. A keyframe carries its parameter sets.
public struct RemoteDesktopFrame: Sendable {
    public let data: Data
    /// Changes whenever the shown display or its geometry is replaced.
    public let geometry: UInt32

    public init(data: Data, geometry: UInt32) {
        self.data = data
        self.geometry = geometry
    }
}

public enum RemoteDesktopEvent: Sendable {
    case path(RemoteDesktopPath)
    case frame(RemoteDesktopFrame)
    /// The computer confirms the last picture is still what its display shows.
    case unchanged
    /// The computer granted or withdrew this viewer's control lease.
    case control(Bool)
    case stopped(reason: String?)
}

/// The connection to one computer. The session engine implements it.
@MainActor
public protocol RemoteDesktopTransport: AnyObject {
    /// Starts a view-only session. The stream ends after `stopped`.
    func start() -> AsyncStream<RemoteDesktopEvent>
    func requestControl()
    func releaseControl()
    func send(_ input: RemoteDesktopInput)
    func requestKeyframe()
    /// The viewer now shows this layout, so input made against it may be accepted.
    func confirmGeometry(_ geometry: UInt32)
    func stop()
}
