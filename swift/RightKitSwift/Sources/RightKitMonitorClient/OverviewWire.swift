import Foundation

public struct OvVolume: Decodable, Sendable {
    public let name: String
    public let mountPoint: String
    public let totalBytes: Double?
    public let availableBytes: Double?
    public let reclaimableBytes: Double?
    public let diskImage: Bool?
    public let kind: String?

    public init(
        name: String, mountPoint: String, totalBytes: Double?, availableBytes: Double?, reclaimableBytes: Double?,
        diskImage: Bool?, kind: String?
    ) {
        self.name = name
        self.mountPoint = mountPoint
        self.totalBytes = totalBytes
        self.availableBytes = availableBytes
        self.reclaimableBytes = reclaimableBytes
        self.diskImage = diskImage
        self.kind = kind
    }

    public var used: Double {
        guard let totalBytes, let availableBytes, totalBytes > 0 else { return 0 }
        return 1 - availableBytes / totalBytes
    }

    public var isLocalDrive: Bool {
        diskImage != true && kind != "network" && totalBytes != nil && availableBytes != nil
    }
}

public struct OvCleanup: Decodable, Sendable {
    public let safeBytes: Double
    public let reviewBytes: Double
    public let scannedAt: Double
}

public struct OvCachedApps: Decodable, Sendable {
    public struct App: Decodable, Sendable {
        public let sizeBytes: Double?
    }

    public let savedAt: Double?
    public let apps: [App]
}

public struct OvUpdateReport: Decodable, Sendable {
    public struct App: Decodable, Sendable {
        public let state: String
    }

    public let checkedAt: Double?
    public let apps: [App]
}

public enum OvSaved<Value: Sendable>: Sendable {
    case reading
    case missing
    case value(Value)

    public var isReading: Bool {
        if case .reading = self { return true }
        return false
    }

    public var value: Value? {
        if case .value(let value) = self { return value }
        return nil
    }
}

public struct OvLimitRow: Sendable {
    public let label: String
    public let fraction: Double

    public init(label: String, fraction: Double) {
        self.label = label
        self.fraction = fraction
    }
}

public enum OvLogic {
    private static let hour = 3600.0
    private static let day = 86_400.0

    /// Picks the 5-hour and weekly windows, or the first two limits when neither is recognised.
    /// The host supplies the labels for the two named windows.
    public static func pickLimits(_ limits: [MonLimit], fiveHourLabel: String, weeklyLabel: String) -> [OvLimitRow] {
        let five = limits.first { limit in
            guard let seconds = limit.seconds else { return false }
            return abs(seconds - 5 * hour) < 60
        }
        let week = limits.first { limit in
            guard let seconds = limit.seconds else { return false }
            return seconds >= 6 * day && seconds <= 8 * day
        }
        var rows: [OvLimitRow] = []
        if let five { rows.append(OvLimitRow(label: fiveHourLabel, fraction: five.usedFraction)) }
        if let week { rows.append(OvLimitRow(label: weeklyLabel, fraction: week.usedFraction)) }
        if !rows.isEmpty { return rows }
        return limits.prefix(2).map { OvLimitRow(label: $0.label, fraction: $0.usedFraction) }
    }

    /// The index of the first issue at the highest level, when that level is above ok; nil otherwise.
    public static func worstIssueIndex(_ levels: [MonLevel]) -> Int? {
        var worst: Int?
        for (index, level) in levels.enumerated() where level != .ok {
            if worst == nil || level > levels[worst!] { worst = index }
        }
        return worst
    }
}
