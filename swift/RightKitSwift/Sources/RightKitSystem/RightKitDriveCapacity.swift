#if os(macOS)
/// When a drive counts as filling up or almost full, and the alerts that follow.
public enum RightKitDriveCapacity {
    public static let warningFraction = 0.7
    public static let criticalFraction = 0.9
    public static let warningPercent = Int((warningFraction * 100).rounded())
    public static let criticalPercent = Int((criticalFraction * 100).rounded())

    public enum Level: Equatable, Sendable {
        case filling
        case almostFull

        /// The percentage at which the level starts.
        public var percent: Int {
            self == .filling ? RightKitDriveCapacity.warningPercent : RightKitDriveCapacity.criticalPercent
        }
    }

    public static func level(usedFraction: Double) -> Level? {
        if usedFraction >= criticalFraction { return .almostFull }
        return usedFraction >= warningFraction ? .filling : nil
    }
}

/// Raises one alert each time a drive climbs a level. What is already over one at launch is reported.
public struct RightKitDriveAlertWatch: Sendable {
    public struct Raised: Equatable, Sendable {
        public let id: String
        public let level: RightKitDriveCapacity.Level
        public let usedPercent: Int
    }

    private var tracker = RightKitThresholdTracker(
        thresholds: [RightKitDriveCapacity.warningPercent, RightKitDriveCapacity.criticalPercent],
        holdsUntilClear: true)

    public init() {}

    /// One pass over every drive present; a drive with no reading is left out.
    public mutating func observe(_ drives: [(id: String, usedFraction: Double?)]) -> [Raised] {
        let readings = drives.compactMap { drive in drive.usedFraction.map { (id: drive.id, percent: $0 * 100) } }
        return tracker.observeAll(readings, launchLevel: RightKitDriveCapacity.warningPercent).compactMap { raised in
            guard let fraction = drives.first(where: { $0.id == raised.id })?.usedFraction else { return nil }
            return Raised(
                id: raised.id,
                level: raised.threshold == RightKitDriveCapacity.criticalPercent ? .almostFull : .filling,
                usedPercent: Int((fraction * 100).rounded()))
        }
    }
}
#endif
