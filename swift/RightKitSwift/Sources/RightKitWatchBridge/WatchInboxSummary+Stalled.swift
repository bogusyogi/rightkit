public extension WatchInboxSummary {
    /// Recordings are still waiting and the last attempt said why.
    var isStalled: Bool {
        if case .pending(_, .some) = self { return true }
        return false
    }
}

public extension WatchRecordingStorage {
    /// Whether to show the inbox as stalled. `afterRun` is false when the drain just asked for was
    /// only queued: nothing shows as stalled then, and the store is not read.
    func showsStalled(afterRun ran: Bool = true) -> Bool {
        ran && WatchInboxSummary(try? status()).isStalled
    }
}
