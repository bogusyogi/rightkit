import Foundation

/// The cleanup section's rules: which findings can move, what stays selected, and how a report is kept current.
/// Pure functions over the wire types; the caller keeps the state and the wording.
public enum CleanupRules {
    /// A report older than this many seconds is stale and is scanned again when auto scan is on.
    public static let staleSeconds: Double = 600

    public static func isStale(scannedAt seconds: Int64, now: Double = Date().timeIntervalSince1970) -> Bool {
        now - Double(seconds) > staleSeconds
    }

    public static func eligible(_ findings: [CleanupAPI.Finding]) -> [CleanupAPI.Finding] {
        findings.filter(\.movable)
    }

    public static func safe(_ findings: [CleanupAPI.Finding]) -> [CleanupAPI.Finding] {
        eligible(findings).filter { $0.risk == "safe" }
    }

    public static func review(_ findings: [CleanupAPI.Finding]) -> [CleanupAPI.Finding] {
        eligible(findings).filter { $0.risk == "review" }
    }

    public static func held(_ findings: [CleanupAPI.Finding]) -> [CleanupAPI.Finding] {
        findings.filter { !$0.movable }
    }

    /// The findings "Free up" selects: safe ones, plus the Chrome signing copies.
    public static func freeable(_ findings: [CleanupAPI.Finding]) -> [CleanupAPI.Finding] {
        eligible(findings).filter { $0.risk == "safe" || $0.ruleId == "chrome-signing-copies" }
    }

    public static func chosen(_ findings: [CleanupAPI.Finding], selected: Set<String>) -> [CleanupAPI.Finding] {
        eligible(findings).filter { selected.contains($0.id) }
    }

    /// The selection a first report starts with: the movable findings the engine preselects.
    public static func initialSelection(_ findings: [CleanupAPI.Finding]) -> Set<String> {
        Set(eligible(findings).filter(\.preselected).map(\.id))
    }

    /// The selection kept across a later report: only the movable findings that were selected.
    public static func keptSelection(_ findings: [CleanupAPI.Finding], selected: Set<String>) -> Set<String> {
        Set(eligible(findings).filter { selected.contains($0.id) }.map(\.id))
    }

    /// The findings still waiting for confirmation after a new report, or nil when none remain.
    public static func stillWaiting(_ waiting: [CleanupAPI.Finding], in findings: [CleanupAPI.Finding]) -> [CleanupAPI.Finding]? {
        let now = eligible(findings)
        let kept = now.filter { item in waiting.contains { $0.id == item.id } }
        return kept.isEmpty ? nil : kept
    }

    /// The findings that left the drive: those sent and not listed as skipped.
    public static func gone(sent: [CleanupAPI.Finding], skipped: [CleanupAPI.Skipped]) -> Set<String> {
        let left = Set(skipped.map(\.path))
        return Set(sent.filter { !left.contains($0.path) }.map(\.id))
    }

    /// The report with the gone findings dropped. The totals and the scan time are kept as they were.
    public static func dropping(_ report: CleanupAPI.Report, gone: Set<String>) -> CleanupAPI.Report {
        CleanupAPI.Report(
            chromeSnapshots: report.chromeSnapshots,
            findings: report.findings.filter { !gone.contains($0.id) },
            safeBytes: report.safeBytes,
            reviewBytes: report.reviewBytes,
            scannedAt: report.scannedAt
        )
    }
}

/// How much of a group of findings is selected.
public enum CleanupSelection: Equatable, Sendable {
    case none, some, all
}

extension CleanupModel {
    public func selection(of findings: [CleanupAPI.Finding]) -> CleanupSelection {
        let count = findings.filter { selected.contains($0.id) }.count
        return count == 0 ? .none : count == findings.count ? .all : .some
    }
}

/// Where an item of a cleanup run is now.
public enum CleanupItemState: Equatable, Sendable {
    case restored
    /// The run stopped before its result was known.
    case unknown
    case inTrash
    case notRestorable
}

public extension CleanupAPI.ActivityItem {
    var state: CleanupItemState {
        if isRestored { return .restored }
        if interrupted != nil { return .unknown }
        return trashPath != nil ? .inTrash : .notRestorable
    }
}

public extension CleanupAPI.Activity {
    /// The items not put back yet.
    var remaining: [CleanupAPI.ActivityItem] { items.filter { !$0.isRestored } }

    var canRestore: Bool { items.contains { $0.state == .inTrash } }

    /// The parts of the run to warn about, or nil when it finished cleanly.
    var issues: (unknown: Int, skipped: Int, interrupted: Bool)? {
        let found = (unknown: unknown ?? 0, skipped: skipped ?? 0, interrupted: recovered ?? false)
        return found.unknown > 0 || found.skipped > 0 || found.interrupted ? found : nil
    }
}
