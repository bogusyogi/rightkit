#if os(macOS)
import RightKitSystem

/// What usage alerts are judged on: every reading but the machine's own, once for each change.
public struct UsageAlertFeed {
    private var gate = RightKitChangeGate<[UsageSnapshot]>()

    public init() {}

    /// Nil when nothing alerts care about changed. Paced readings move with the clock, so with `paced`
    /// every set is let through.
    public mutating func admit(_ snapshots: [UsageSnapshot], paced: Bool) -> [UsageSnapshot]? {
        let usage = snapshots.filter { $0.kind != .system }
        return gate.admits(usage, always: paced) ? usage : nil
    }
}
#endif
