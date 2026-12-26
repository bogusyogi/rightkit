#if !os(watchOS)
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

/// How traffic to a paired runtime travels.
public enum DaemonTrustMode: Equatable, Sendable {
    case deviceLink, https, plainHTTP
}

public extension DaemonConfig {
    var trustMode: DaemonTrustMode {
        if linkPeerID != nil { return .deviceLink }
        return usesTLS ? .https : .plainHTTP
    }
}
#endif
