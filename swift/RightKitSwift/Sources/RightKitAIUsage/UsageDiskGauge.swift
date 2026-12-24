import Foundation
import RightKitSystem

/// The rows of a gauge of local drives: one for each volume, with an optional row for what could be freed.
public enum RightKitDiskGauge {
    public static func rowID(volume: String) -> String { "disk:" + volume }
    public static func reclaimRowID(for rowID: String) -> String { "reclaim:" + rowID }

    /// The drives among the rows. A mounted disk image is not one.
    public static func drives(in windows: [UsageLimitWindow], isImage: (String) -> Bool) -> [UsageLimitWindow] {
        windows.filter { $0.id.hasPrefix("disk:") && !isImage($0.id) }
    }

    /// The drives that have a used share to show.
    public static func measuredDrives(in windows: [UsageLimitWindow],
                                      isImage: (String) -> Bool) -> [UsageLimitWindow] {
        drives(in: windows, isImage: isImage).filter { $0.usedFraction != nil }
    }

    /// The text of the row that says what could be freed on a drive.
    public static func reclaimable(for rowID: String, in windows: [UsageLimitWindow]) -> String? {
        let reclaim = reclaimRowID(for: rowID)
        return windows.first { $0.id == reclaim }?.detail
    }
}

#if os(macOS)
extension RightKitDiskGauge {
    /// The gauge's reading while it is current. A missing or stale one says nothing about the drives.
    public static func current(_ gaugeID: String, in snapshots: [UsageSnapshot]) -> UsageSnapshot? {
        snapshots.first { $0.id == gaugeID && !$0.status.isStale }
    }
}

extension UsageStore {
    /// Someone is looking at the drives: what was cached about their capacities is dropped, then the gauge
    /// is read again. Looking away does nothing.
    @discardableResult
    public func lookAtDrives(_ looking: Bool, gaugeID: String, forget: () -> Void) -> Task<Void, Never>? {
        guard looking else { return nil }
        forget()
        return refresh(providerID: gaugeID)
    }
}

/// One alert each time a drive of the gauge climbs a capacity level. A stale reading is not looked at.
@MainActor
public final class RightKitDiskGaugeWatcher {
    public struct Alert: Equatable, Sendable {
        public let level: RightKitDriveCapacity.Level
        public let name: String
        public let detail: String
        public let usedPercent: Int

        public init(level: RightKitDriveCapacity.Level, name: String, detail: String, usedPercent: Int) {
            self.level = level
            self.name = name
            self.detail = detail
            self.usedPercent = usedPercent
        }

        public var critical: Bool { level == .almostFull }
    }

    private var watch = RightKitDriveAlertWatch()
    private let gaugeID: String
    private let isImage: (String) -> Bool
    private let detail: (_ free: String, _ reclaimable: String?) -> String
    private let deliver: (Alert) -> Void

    public init(gaugeID: String, isImage: @escaping (String) -> Bool,
                detail: @escaping (_ free: String, _ reclaimable: String?) -> String,
                deliver: @escaping (Alert) -> Void) {
        self.gaugeID = gaugeID
        self.isImage = isImage
        self.detail = detail
        self.deliver = deliver
    }

    public func observe(_ snapshots: [UsageSnapshot]) {
        guard let disks = RightKitDiskGauge.current(gaugeID, in: snapshots) else { return }
        let drives = RightKitDiskGauge.drives(in: disks.windows, isImage: isImage)
        for raised in watch.observe(drives.map { (id: $0.id, usedFraction: $0.usedFraction) }) {
            guard let drive = drives.first(where: { $0.id == raised.id }) else { continue }
            deliver(Alert(
                level: raised.level,
                name: drive.label,
                detail: detail(drive.detail ?? "",
                               RightKitDiskGauge.reclaimable(for: drive.id, in: disks.windows)),
                usedPercent: raised.usedPercent))
        }
    }
}
#endif
