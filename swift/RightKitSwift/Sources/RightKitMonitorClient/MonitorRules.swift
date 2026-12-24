import Foundation

public enum MonLevel: Int, Comparable, Sendable {
    case ok = 0
    case warn
    case bad

    public static func < (lhs: MonLevel, rhs: MonLevel) -> Bool { lhs.rawValue < rhs.rawValue }

    public static func usage(_ fraction: Double) -> MonLevel {
        if fraction >= 0.9 { return .bad }
        if fraction >= 0.7 { return .warn }
        return .ok
    }

    public static func pressure(_ text: String) -> MonLevel {
        let s = text.lowercased()
        if s.contains("critical") || s.contains("urgent") { return .bad }
        if s.contains("warn") || s.contains("elevated") { return .warn }
        return .ok
    }
}

/// Axis rules for charts whose values are percentages (0 to 100) or plain amounts.
public enum MonAxis {
    public static func level(_ percent: Double) -> MonLevel {
        if percent >= 90 { return .bad }
        if percent >= 70 { return .warn }
        return .ok
    }

    public static func niceMax(_ value: Double) -> Double {
        if value <= 0 { return 1 }
        var power = 1.0
        while power * 10 <= value { power *= 10 }
        while power > value { power /= 10 }
        let fraction = value / power
        return (fraction <= 1 ? 1 : fraction <= 2 ? 2 : fraction <= 5 ? 5 : 10) * power
    }
}

public enum MonSortKey: String, CaseIterable, Identifiable, Sendable {
    case memory, cpu, name, threads, started

    public var id: String { rawValue }

    public var defaultDir: MonSortDir { self == .name ? .asc : .desc }
}

public enum MonSortDir: Sendable {
    case asc, desc

    public var flipped: MonSortDir { self == .asc ? .desc : .asc }
}

public enum MonProcessRules {
    /// A process above this CPU share is flagged as hot.
    public static let hotCPUPercent: Double = 90

    /// Operating-system process names that are never offered for quit or force quit.
    public static let protectedNames: Set<String> = [
        "kernel_task", "windowserver", "launchd", "loginwindow",
        "secure system", "system", "system idle process", "system interrupts", "registry", "memory compression",
    ]

    /// True for a process the host must not act on. Hosts add their own names through `extraProtectedNames`.
    public static func isSystem(_ p: MonProcess, extraProtectedNames: Set<String> = []) -> Bool {
        let name = p.name.lowercased()
        return !p.canAct || p.refusal != nil || protectedNames.contains(name) || extraProtectedNames.contains(name)
    }

    public static func matches(_ p: MonProcess, query: String) -> Bool {
        if p.name.lowercased().contains(query) { return true }
        if (p.bundleId ?? "").lowercased().contains(query) { return true }
        return p.members.contains { $0.name.lowercased().contains(query) }
    }

    public static func isHot(_ p: MonProcess) -> Bool { p.cpuUsagePercent > hotCPUPercent }
}

public enum MonSensorRules {
    public static func isCpuTemperature(_ name: String) -> Bool {
        let lower = name.lowercased()
        return lower.contains("cpu") || lower.contains("core") || lower.contains("package")
    }
}

public enum MonVolumeRules {
    /// The reclaimable bytes a drive reports, when they are large enough to mention; nil otherwise.
    public static func significantReclaimable(total: Double?, reclaimable: Double?) -> Double? {
        guard let reclaimable, let total, total > 0 else { return nil }
        return reclaimable >= 1e9 && reclaimable >= total * 0.02 ? reclaimable : nil
    }
}

/// What a machine's swap space reads.
public enum MonSwap: Equatable, Sendable {
    case unknown
    /// The machine has no swap space.
    case none
    case space(used: Double?, total: Double)

    public init(used: Double?, total: Double?) {
        guard let total else {
            self = .unknown
            return
        }
        self = total == 0 ? .none : .space(used: used, total: total)
    }
}
