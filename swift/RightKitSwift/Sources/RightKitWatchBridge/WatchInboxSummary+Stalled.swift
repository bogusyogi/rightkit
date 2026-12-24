public extension WatchInboxSummary {
    /// Recordings are still waiting and the last attempt said why.
    var isStalled: Bool {
        if case .pending(_, .some) = self { return true }
        return false
    }
}
