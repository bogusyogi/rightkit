/// Whether the connection to a paired runtime is encrypted by HTTPS or stays on the local network.
public enum DaemonTrustState: Equatable, Sendable {
    case encrypted
    case local
}

public extension DaemonConfig {
    var trustState: DaemonTrustState {
        usesTLS ? .encrypted : .local
    }
}
