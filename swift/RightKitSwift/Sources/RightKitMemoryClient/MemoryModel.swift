import Foundation
import Observation
import RightKitEngineClient

/// The engine command names a memory service answers to. The host app supplies them.
public struct MemoryMethods: Sendable {
    public let status: String
    public let freshness: String
    public let restart: String
    public let logs: String
    public let notes: String
    public let context: String
    public let reviewList: String
    public let reviewDecide: String
    public let reviewPrepare: String

    public init(
        status: String, freshness: String, restart: String, logs: String, notes: String,
        context: String, reviewList: String, reviewDecide: String, reviewPrepare: String
    ) {
        self.status = status
        self.freshness = freshness
        self.restart = restart
        self.logs = logs
        self.notes = notes
        self.context = context
        self.reviewList = reviewList
        self.reviewDecide = reviewDecide
        self.reviewPrepare = reviewPrepare
    }
}

/// The error text for a failed engine call: the engine's message when it sent one.
func memoryErrorText(_ error: any Error) -> String {
    if let engine = error as? EngineError { return engine.message }
    return String(describing: error)
}

@MainActor
@Observable
public final class MemoryModel {
    private let engine: any EngineClient
    private let methods: MemoryMethods
    private let refreshSeconds: Int
    private let logLines: Int
    private let notesLimit: Int
    public let reviewPage: Int

    public private(set) var status: MemoryStatus?
    public private(set) var statusError: String?
    public private(set) var freshness: MemoryFreshness?
    public private(set) var freshnessError: String?
    public private(set) var logs: MemoryLogs?
    public private(set) var logsError: String?
    public private(set) var logsLoading = false
    public private(set) var memory: MemoryNoteList?
    public private(set) var memoryError: String?
    public private(set) var memoryLoading = false
    public private(set) var context: MemoryContext?
    public private(set) var contextError: String?
    public private(set) var contextLoading = false

    public private(set) var reviewList: MemoryReviewList?
    public private(set) var reviewError: String?
    public private(set) var reviewLoading = false
    public private(set) var reviewBusyID: String?
    public private(set) var prepared: MemoryReviewPrepared?
    public private(set) var prepareError: String?
    public private(set) var preparing = false
    public private(set) var reviewOnlyUndecided = true
    public private(set) var reviewShown: Int
    public var editingID: String?
    public var editText = ""

    public var confirmRestart = false
    public private(set) var restarting = false
    public private(set) var restartError: String?

    @ObservationIgnored public let sync: MemorySyncModel

    public init(
        engine: any EngineClient,
        methods: MemoryMethods,
        sync: MemorySyncModel,
        refreshSeconds: Int,
        logLines: Int,
        notesLimit: Int,
        reviewPage: Int
    ) {
        self.engine = engine
        self.methods = methods
        self.sync = sync
        self.refreshSeconds = refreshSeconds
        self.logLines = logLines
        self.notesLimit = notesLimit
        self.reviewPage = reviewPage
        self.reviewShown = reviewPage
    }

    public func load() async {
        await refresh()
    }

    public func run(initialLoad: Bool) async {
        if initialLoad { await refresh() }
        while !Task.isCancelled {
            try? await Task.sleep(for: .seconds(refreshSeconds))
            if Task.isCancelled { break }
            await refresh()
        }
    }

    public func refresh() async {
        do {
            status = try await engine.call(methods.status, EngineEmpty(), as: MemoryStatus.self, timeout: .seconds(10))
            statusError = nil
        } catch {
            statusError = memoryErrorText(error)
        }
        do {
            freshness = try await engine.call(methods.freshness, EngineEmpty(), as: MemoryFreshness.self, timeout: .seconds(10))
            freshnessError = nil
        } catch {
            freshnessError = memoryErrorText(error)
        }
    }

    public func restart() async {
        restarting = true
        defer { restarting = false }
        do {
            _ = try await engine.call(methods.restart, params: Data("{}".utf8), timeout: .seconds(30))
            restartError = nil
            confirmRestart = false
            await refresh()
        } catch {
            restartError = memoryErrorText(error)
        }
    }

    public func loadLogs() async {
        logsLoading = true
        defer { logsLoading = false }
        do {
            logs = try await engine.call(methods.logs, MemoryLogsParams(lines: logLines), as: MemoryLogs.self, timeout: .seconds(20))
            logsError = nil
        } catch {
            logsError = memoryErrorText(error)
        }
    }

    public func loadMemory() async {
        memoryLoading = true
        defer { memoryLoading = false }
        do {
            memory = try await engine.call(methods.notes, MemoryNotesParams(limit: notesLimit), as: MemoryNoteList.self, timeout: .seconds(20))
            memoryError = nil
        } catch {
            memoryError = memoryErrorText(error)
        }
    }

    public func loadReview() async {
        reviewLoading = true
        defer { reviewLoading = false }
        do {
            reviewList = try await engine.call(methods.reviewList, EngineEmpty(), as: MemoryReviewList.self, timeout: .seconds(20))
            reviewError = nil
        } catch {
            reviewError = memoryErrorText(error)
        }
    }

    public func decide(_ item: MemoryReviewItem, _ decision: String, corrected: String? = nil) async {
        reviewBusyID = item.id
        defer { reviewBusyID = nil }
        do {
            let params = MemoryReviewDecideParams(
                id: item.id, decision: decision, reason: nil, corrected: corrected,
                reviewedLineSha256: item.reviewedLineSha256
            )
            _ = try await engine.call(methods.reviewDecide, params, as: MemoryJSON.self, timeout: .seconds(20))
            editingID = nil
            prepared = nil
            await loadReview()
        } catch {
            reviewError = memoryErrorText(error)
        }
    }

    public func prepareApproved() async {
        preparing = true
        defer { preparing = false }
        do {
            prepared = try await engine.call(methods.reviewPrepare, EngineEmpty(), as: MemoryReviewPrepared.self, timeout: .seconds(30))
            prepareError = nil
        } catch {
            prepareError = memoryErrorText(error)
        }
    }

    private var reviewPool: [MemoryReviewItem] {
        let items = reviewList?.items ?? []
        return reviewOnlyUndecided ? items.filter { $0.decision == nil } : items
    }

    /// The memories under review that are on screen.
    public var reviewVisible: [MemoryReviewItem] { Array(reviewPool.prefix(reviewShown)) }

    public var reviewLeft: Int { max(0, reviewPool.count - reviewShown) }

    public func showMoreReview() { reviewShown += reviewPage }

    public func filterReview(onlyUndecided: Bool) {
        reviewOnlyUndecided = onlyUndecided
        reviewShown = reviewPage
    }

    public func canSaveCorrection(of item: MemoryReviewItem) -> Bool {
        reviewBusyID != item.id && editText != item.content
            && !editText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    /// Whether the approved file would hold anything.
    public var canPrepare: Bool {
        !preparing && ((reviewList?.approved ?? 0) > 0 || (reviewList?.tombstones ?? 0) > 0)
    }

    public func startEditing(_ item: MemoryReviewItem) {
        editingID = item.id
        editText = item.decision?.correctedContent ?? item.content
    }

    public func loadContext() async {
        contextLoading = true
        defer { contextLoading = false }
        do {
            context = try await engine.call(methods.context, EngineEmpty(), as: MemoryContext.self, timeout: .seconds(20))
            contextError = nil
        } catch {
            contextError = memoryErrorText(error)
        }
    }
}
