#if !os(watchOS)
import RightKitAgentClient

extension DaemonStore {
    /// Stops `previous`, then starts a model for a session on the active computer; nil when none is paired.
    public func openSession(
        replacing previous: SessionViewModel?,
        make: @MainActor (_ daemonID: String, _ client: any DaemonClienting) -> SessionViewModel
    ) -> SessionViewModel? {
        previous?.stop()
        guard let active, let client = client() else { return nil }
        let model = make(active.base, client)
        model.start()
        return model
    }
}
#endif
