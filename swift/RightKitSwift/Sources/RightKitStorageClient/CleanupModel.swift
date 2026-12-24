import Foundation
import Observation
import RightKitEngineClient

public struct CleanupNote: Sendable, Equatable {
    public enum Tone: Sendable, Equatable {
        case ok
        case warn
    }

    public var tone: Tone
    public var text: String
    public var detail: String?

    public init(tone: Tone, text: String, detail: String?) {
        self.tone = tone
        self.text = text
        self.detail = detail
    }
}

public enum CleanupPane: String, Sendable, Hashable {
    case findings
    case history
}

/// The summed size of some findings, and how far the sum can be trusted.
public struct CleanupTotal: Sendable, Equatable {
    public enum Bound: Sendable, Equatable {
        case exact
        case atLeast
        case upTo
    }

    public let bytes: Int64
    public let bound: Bound

    public init(_ findings: [CleanupAPI.Finding]) {
        bytes = findings.reduce(Int64(0)) { $0 + $1.bytes }
        bound =
            findings.contains { $0.partial } ? .atLeast : (findings.contains { $0.isUpperBound } ? .upTo : .exact)
    }
}

extension CleanupAPI.VolumeFree {
    /// How much the free space moved, as observed.
    public var availableChange: Int64 { afterAvailable - beforeAvailable }

    /// The same change with its direction, so that the sign is never read twice.
    public var freeSpaceChange: CleanupFreeSpaceChange {
        let change = availableChange
        return change == 0 ? .unchanged : change > 0 ? .gained(change) : .lost(abs(change))
    }
}

/// Which way the free space of a volume moved, and by how many bytes.
public enum CleanupFreeSpaceChange: Equatable, Sendable {
    case unchanged
    case gained(Int64)
    case lost(Int64)
}

/// The words a host supplies. The model holds no user-facing copy of its own.
public struct CleanupCopy: Sendable {
    public let total: @Sendable (CleanupTotal) -> String
    public let headingLooking: String
    public let headingNothing: String
    /// Takes the total text.
    public let headingCanGo: @Sendable (String) -> String
    /// Takes the number of movable findings, the scan time and whether a scan is running.
    public let subheading: @Sendable (Int, Int64, Bool) -> String
    /// Takes the number of findings waiting.
    public let confirmTitle: @Sendable (Int) -> String
    /// Takes the number of findings, the total text and whether the size is an estimate.
    public let confirmMessage: @Sendable (Int, String, Bool) -> String
    public let freeSpaceLine: @Sendable (CleanupAPI.VolumeFree) -> String
    /// Takes the joined free space lines.
    public let freeSpaceDetail: @Sendable (String) -> String
    /// Takes the path and the reason.
    public let skippedLine: @Sendable (String, String) -> String
    /// Takes the bytes moved, the items moved and the number skipped.
    public let partlyMoved: @Sendable (Int64, Int, Int) -> String
    /// Takes the bytes moved and the items moved.
    public let movedWithWarning: @Sendable (Int64, Int) -> String
    /// Takes the bytes moved and the items moved.
    public let moved: @Sendable (Int64, Int) -> String
    /// Takes the bytes restored, the items restored and the number skipped.
    public let partlyRestored: @Sendable (Int64, Int, Int) -> String
    /// Takes the bytes restored and the items restored.
    public let restoredWithWarning: @Sendable (Int64, Int) -> String
    /// Takes the bytes restored and the items restored.
    public let restored: @Sendable (Int64, Int) -> String

    public init(
        total: @escaping @Sendable (CleanupTotal) -> String,
        headingLooking: String,
        headingNothing: String,
        headingCanGo: @escaping @Sendable (String) -> String,
        subheading: @escaping @Sendable (Int, Int64, Bool) -> String,
        confirmTitle: @escaping @Sendable (Int) -> String,
        confirmMessage: @escaping @Sendable (Int, String, Bool) -> String,
        freeSpaceLine: @escaping @Sendable (CleanupAPI.VolumeFree) -> String,
        freeSpaceDetail: @escaping @Sendable (String) -> String,
        skippedLine: @escaping @Sendable (String, String) -> String,
        partlyMoved: @escaping @Sendable (Int64, Int, Int) -> String,
        movedWithWarning: @escaping @Sendable (Int64, Int) -> String,
        moved: @escaping @Sendable (Int64, Int) -> String,
        partlyRestored: @escaping @Sendable (Int64, Int, Int) -> String,
        restoredWithWarning: @escaping @Sendable (Int64, Int) -> String,
        restored: @escaping @Sendable (Int64, Int) -> String
    ) {
        self.total = total
        self.headingLooking = headingLooking
        self.headingNothing = headingNothing
        self.headingCanGo = headingCanGo
        self.subheading = subheading
        self.confirmTitle = confirmTitle
        self.confirmMessage = confirmMessage
        self.freeSpaceLine = freeSpaceLine
        self.freeSpaceDetail = freeSpaceDetail
        self.skippedLine = skippedLine
        self.partlyMoved = partlyMoved
        self.movedWithWarning = movedWithWarning
        self.moved = moved
        self.partlyRestored = partlyRestored
        self.restoredWithWarning = restoredWithWarning
        self.restored = restored
    }
}

private struct CleanupNotchState: Decodable {
    struct Settings: Decodable {
        let hubAutoScan: Bool?
    }

    let settings: Settings?
}

@MainActor
@Observable
public final class CleanupModel {
    public var report: CleanupAPI.Report?
    public var history: [CleanupAPI.Activity] = []
    public var historyWarnings: [String] = []
    public var historyError: String?
    public var selected: Set<String> = []
    public var pending: [CleanupAPI.Finding]?
    public var confirmOpen = false
    public var pane = CleanupPane.findings
    public var busy = false
    public var refreshing = false
    public var error: String?
    public var note: CleanupNote?
    public var restoreIssue: [String: String] = [:]
    public var expanded: Set<String> = []
    public var heldOpen = false
    public var aboutOpen = false

    private let client: CleanupClient
    private let copy: CleanupCopy
    private let notchState: @Sendable () async -> Data?
    @ObservationIgnored private var seeded = false
    @ObservationIgnored private var scanning = false
    @ObservationIgnored private var again = false
    @ObservationIgnored private var started = false

    /// `notchState` is the host's notch state as JSON, nil when it cannot be read.
    public init(engine: any EngineClient, copy: CleanupCopy, notchState: @escaping @Sendable () async -> Data?) {
        client = CleanupClient(engine: engine)
        self.copy = copy
        self.notchState = notchState
    }

    public var all: [CleanupAPI.Finding] { report?.findings ?? [] }
    public var eligible: [CleanupAPI.Finding] { CleanupRules.eligible(all) }
    public var safe: [CleanupAPI.Finding] { CleanupRules.safe(all) }
    public var review: [CleanupAPI.Finding] { CleanupRules.review(all) }
    public var held: [CleanupAPI.Finding] { CleanupRules.held(all) }
    public var freeable: [CleanupAPI.Finding] { CleanupRules.freeable(all) }
    public func freeUp() { selected = Set(freeable.map(\.id)) }
    public var chosen: [CleanupAPI.Finding] { CleanupRules.chosen(all, selected: selected) }

    public var heading: String {
        guard report != nil else { return copy.headingLooking }
        let list = eligible
        return list.isEmpty ? copy.headingNothing : copy.headingCanGo(copy.total(CleanupTotal(list)))
    }

    public var subheading: String? {
        guard let report else { return nil }
        return copy.subheading(eligible.count, report.scannedAt, refreshing)
    }

    public func load(scan: Bool = true) async {
        if started { return }
        started = true
        await loadHistory()
        let allowed = scan ? await autoScanAllowed() : false
        do {
            if let saved = try await client.cached() {
                show(saved)
                if allowed && CleanupRules.isStale(scannedAt: saved.scannedAt) { startRefresh() }
            } else if allowed {
                startRefresh()
            }
        } catch {
            if allowed { startRefresh() }
        }
    }

    private func autoScanAllowed() async -> Bool {
        guard let data = await notchState(),
            let state = try? JSONDecoder().decode(CleanupNotchState.self, from: data)
        else { return true }
        return state.settings?.hubAutoScan != false
    }

    public func loadHistory() async {
        do {
            let next = try await client.history()
            history = next.actions
            historyWarnings = next.warnings
            historyError = nil
        } catch {
            historyError = EngineWire.describe(error)
        }
    }

    private func show(_ next: CleanupAPI.Report) {
        let first = !seeded
        seeded = true
        report = next
        if first {
            selected = CleanupRules.initialSelection(next.findings)
        } else {
            selected = CleanupRules.keptSelection(next.findings, selected: selected)
        }
        if let waiting = pending {
            pending = CleanupRules.stillWaiting(waiting, in: next.findings)
            if pending == nil { confirmOpen = false }
        }
    }

    public func startRefresh() {
        if scanning {
            again = true
            return
        }
        scanning = true
        refreshing = true
        error = nil
        Task { [weak self] in
            await self?.runScans()
        }
    }

    private func runScans() async {
        repeat {
            again = false
            do {
                show(try await client.scan())
            } catch {
                self.error = EngineWire.describe(error)
                again = false
            }
        } while again
        scanning = false
        refreshing = false
    }

    public func toggle(_ id: String) {
        if selected.contains(id) {
            selected.remove(id)
        } else {
            selected.insert(id)
        }
    }

    public func toggleGroup(_ findings: [CleanupAPI.Finding], on: Bool) {
        for finding in findings {
            if on {
                selected.insert(finding.id)
            } else {
                selected.remove(finding.id)
            }
        }
    }

    public func toggleExpanded(_ id: String) {
        if expanded.contains(id) {
            expanded.remove(id)
        } else {
            expanded.insert(id)
        }
    }

    public var canFreeUp: Bool { CleanupModel.canAct(busy: busy, items: freeable.count) }
    public var canMoveChosen: Bool { CleanupModel.canAct(busy: busy, items: chosen.count) }
    /// Freeing up and moving both need an idle model and something to act on.
    nonisolated static func canAct(busy: Bool, items: Int) -> Bool { !busy && items > 0 }

    public func askToMove() {
        pending = chosen
        confirmOpen = true
    }

    public var confirmTitle: String {
        copy.confirmTitle(pending?.count ?? 0)
    }

    public var confirmMessage: String {
        let list = pending ?? []
        let estimated = list.contains { $0.isUpperBound || $0.partial }
        return copy.confirmMessage(list.count, copy.total(CleanupTotal(list)), estimated)
    }

    private func run(_ work: () async throws -> Void) async {
        busy = true
        error = nil
        do {
            try await work()
        } catch {
            self.error = EngineWire.describe(error)
        }
        busy = false
    }

    public func move(_ picked: [CleanupAPI.Finding]) async {
        pending = nil
        confirmOpen = false
        await run {
            let sent = picked.filter(\.movable)
            let result = try await client.apply(sent)
            let warnings = result.warnings ?? []
            let skippedLines = result.skipped.map { copy.skippedLine($0.path, $0.reason) }
            let detail = (skippedLines + warnings).joined(separator: "\n")
            if !result.skipped.isEmpty {
                note = CleanupNote(
                    tone: .warn,
                    text: copy.partlyMoved(result.movedBytes, result.movedItems, result.skipped.count),
                    detail: detail
                )
            } else if !warnings.isEmpty {
                note = CleanupNote(
                    tone: .warn,
                    text: copy.movedWithWarning(result.movedBytes, result.movedItems),
                    detail: detail
                )
            } else {
                let free = (result.freeSpace ?? []).map(copy.freeSpaceLine).joined(separator: " ")
                note = CleanupNote(
                    tone: .ok,
                    text: copy.moved(result.movedBytes, result.movedItems),
                    detail: free.isEmpty ? nil : copy.freeSpaceDetail(free)
                )
            }
            let gone = CleanupRules.gone(sent: sent, skipped: result.skipped)
            if let current = report {
                report = CleanupRules.dropping(current, gone: gone)
            }
            selected = selected.subtracting(gone)
            await loadHistory()
            startRefresh()
        }
    }

    public func restore(_ id: String) async {
        await run {
            restoreIssue[id] = nil
            let result = try await client.restore(id: id)
            let skippedLines = result.skipped.map { copy.skippedLine($0.path, $0.reason) }
            let detail = skippedLines.joined(separator: "\n")
            let warnings = result.warnings ?? []
            if !result.skipped.isEmpty { restoreIssue[id] = detail }
            if !result.skipped.isEmpty {
                note = CleanupNote(
                    tone: .warn,
                    text: copy.partlyRestored(result.restoredBytes, result.restoredItems, result.skipped.count),
                    detail: warnings.joined(separator: "\n")
                )
            } else if !warnings.isEmpty {
                note = CleanupNote(
                    tone: .warn,
                    text: copy.restoredWithWarning(result.restoredBytes, result.restoredItems),
                    detail: warnings.joined(separator: "\n")
                )
            } else {
                note = CleanupNote(
                    tone: .ok, text: copy.restored(result.restoredBytes, result.restoredItems), detail: nil)
            }
            await loadHistory()
            startRefresh()
        }
    }
}
