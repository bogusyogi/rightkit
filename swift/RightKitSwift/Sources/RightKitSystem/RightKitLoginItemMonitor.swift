#if os(macOS)
import Foundation

/// A login item's status as published to a window: read often while somebody looks and seldom
/// otherwise, and followed while it waits for the person's approval.
@MainActor
public final class RightKitLoginItemMonitor {
    private let read: @Sendable () -> RightKitLoginItemStatus
    private let approval: RightKitLoginItemWatch
    private let viewed: () -> Bool
    private let changed: (_ urgent: Bool) -> Void
    private var cache = RightKitTimedValue<String>()

    /// `changed` is called for each reading while approval is awaited; `urgent` is true once it is settled.
    public convenience init(
        _ item: RightKitLoginItem, viewed: @escaping () -> Bool, changed: @escaping (_ urgent: Bool) -> Void
    ) {
        self.init(every: 3, read: { item.status }, viewed: viewed, changed: changed)
    }

    init(
        every interval: TimeInterval, read: @escaping @Sendable () -> RightKitLoginItemStatus,
        viewed: @escaping () -> Bool, changed: @escaping (_ urgent: Bool) -> Void
    ) {
        self.read = read
        approval = RightKitLoginItemWatch(every: interval, lasting: 600, read: read)
        self.viewed = viewed
        self.changed = changed
    }

    /// The status word, at most 3 seconds old while viewed and 60 otherwise.
    public var state: String { cache.value(lifetime: viewed() ? 3 : 60) { read().rawValue } }

    /// The next read asks the system again.
    public func forget() { cache.forget() }

    /// Follows the item if it now waits for approval, and stops following otherwise.
    public func followApproval() {
        approval.stop()
        guard state == RightKitLoginItemStatus.requiresApproval.rawValue else { return }
        approval.start { [weak self] status in
            _ = self?.cache.value(lifetime: 0) { status.rawValue }
            self?.changed(status != .requiresApproval)
        }
    }

    public func stop() { approval.stop() }
}
#endif
