#if !os(watchOS)
import Foundation

extension ProtocolEvent: SessionLifecycleEvent {}

/// Feeds a `SessionLifecycleCoordinator` from a daemon client.
public struct DaemonSessionLifecycleTransport: SessionLifecycleTransport {
    private let client: any DaemonClienting

    public init(client: any DaemonClienting) {
        self.client = client
    }

    public func eventHistory(session id: String) async throws -> [ProtocolEvent] {
        try await client.eventHistory(session: id)
    }

    public func events(session id: String, after sequence: Int) -> AsyncThrowingStream<ProtocolEvent, Error> {
        client.events(session: id, after: sequence)
    }
}
#endif
