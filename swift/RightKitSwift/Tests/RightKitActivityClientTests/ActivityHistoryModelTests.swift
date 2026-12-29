import Foundation
import RightKitEngineClient
import Testing
@testable import RightKitActivityClient

private final class ScriptedActivityEngine: EngineClient, @unchecked Sendable {
    private let lock = NSLock()
    private var replies: [Result<Data, Error>]
    private var recordedRequests: [(method: String, params: Data)] = []

    init(replies: [Result<Data, Error>]) {
        self.replies = replies
    }

    var requests: [(method: String, params: Data)] {
        lock.withLock { recordedRequests }
    }

    func call(
        _ method: String,
        params: Data,
        timeout: Duration?,
        onEvent: (@Sendable (Data) -> Void)?
    ) async throws -> Data {
        let next: Result<Data, Error> = lock.withLock {
            recordedRequests.append((method, params))
            guard !replies.isEmpty else {
                return .failure(EngineError(code: "no_reply", message: "no scripted reply", retryable: false))
            }
            return replies.removeFirst()
        }
        return try next.get()
    }

    func subscribe(_ topics: [String]) -> AsyncThrowingStream<EngineEvent, Error> {
        AsyncThrowingStream { $0.finish() }
    }

    var lifecycle: AsyncStream<EngineLifecycle> {
        AsyncStream { continuation in
            continuation.yield(.ready)
            continuation.finish()
        }
    }
}

private func pageJSON(
    entries: [(id: String, at: Int64, kind: String, summary: String, position: String, cursor: String)],
    totals: [(period: String, from: Int64, to: Int64, events: Int, transfers: Int, movedBytes: Int64)] = [],
    unreadable: [String] = [],
    nextCursor: String? = nil
) throws -> Data {
    let entryObjects: [[String: Any]] = entries.map { e in
        [
            "row": [
                "id": e.id,
                "at": e.at,
                "kind": e.kind,
                "summary": e.summary,
            ],
            "position": e.position,
            "cursor": e.cursor,
        ]
    }
    let totalObjects: [[String: Any]] = totals.map { t in
        [
            "period": t.period,
            "from": t.from,
            "to": t.to,
            "events": t.events,
            "transfers": t.transfers,
            "moved_bytes": t.movedBytes,
        ]
    }
    var payload: [String: Any] = [
        "entries": entryObjects,
        "totals": totalObjects,
        "unreadable": unreadable,
    ]
    if let nextCursor {
        payload["next_cursor"] = nextCursor
    }
    return try JSONSerialization.data(withJSONObject: payload)
}

@MainActor
@Suite struct ActivityHistoryModelTests {
    private let wording = ActivityHistoryWording(all: "all", today: "Today", yesterday: "Yesterday")

    @Test func initialLoadingAndUnreadErrorState() async {
        let engine = ScriptedActivityEngine(replies: [
            .failure(EngineError(code: "engine_unavailable", message: "offline", retryable: true))
        ])
        let model = ActivityHistoryModel(engine: engine, kindOrder: ["transfer", "sync"], wording: wording)

        #expect(model.listState == .loading)
        #expect(model.rows == nil)
        #expect(model.error == nil)

        await model.load()

        #expect(model.listState == .unread)
        #expect(model.rows == nil)
        #expect(model.error != nil)
        #expect(engine.requests.map(\.method) == ["activity_page"])
    }

    @Test func emptyPageReportsEmptyState() async throws {
        let engine = ScriptedActivityEngine(replies: [.success(try pageJSON(entries: []))])
        let model = ActivityHistoryModel(engine: engine, kindOrder: ["transfer", "sync"], wording: wording)

        await model.load()

        #expect(model.listState == .empty)
        #expect(model.rows == [])
        #expect(model.kinds.isEmpty)
        #expect(model.visibleTotals.isEmpty)
        #expect(!model.more)
        #expect(model.error == nil)
    }

    @Test func filteringRespectsKindOrderAndHidesTotalsWhenFiltered() async throws {
        let now = Int64(Date().timeIntervalSince1970)
        let firstPage = try pageJSON(
            entries: [
                (id: "r1", at: now, kind: "sync", summary: "Synced", position: "00003", cursor: "c3"),
                (id: "r2", at: now - 60, kind: "transfer", summary: "Sent file", position: "00002", cursor: "c2"),
            ],
            totals: [
                (period: "week", from: now - 604_800, to: now, events: 2, transfers: 1, movedBytes: 4096),
                (period: "month", from: now - 2_592_000, to: now, events: 5, transfers: 3, movedBytes: 8192),
            ],
            unreadable: ["corrupt-log"],
            nextCursor: "c2"
        )
        let secondPage = try pageJSON(
            entries: [
                (id: "r3", at: now - 90_000, kind: "transfer", summary: "Older transfer", position: "00001", cursor: "c1"),
            ],
            nextCursor: nil
        )
        let engine = ScriptedActivityEngine(replies: [.success(firstPage), .success(secondPage)])
        let model = ActivityHistoryModel(
            engine: engine,
            kindOrder: ["transfer", "sync", "backup"],
            wording: wording
        )

        await model.load()

        #expect(model.listState == .listed)
        #expect(model.kinds == ["transfer", "sync"])
        #expect(model.unreadable == ["corrupt-log"])
        #expect(model.more)
        #expect(model.totals.count == 2)
        #expect(model.totals[0].span == .week)
        #expect(model.totals[0].movedBytes == 4096)
        #expect(model.totals[1].span == .month)
        #expect(model.visibleTotals.count == 2)

        model.filter = "transfer"
        #expect(model.currentFilter == "transfer")
        #expect(model.visibleRows.map(\.id) == ["r2"])
        #expect(model.visibleTotals.isEmpty)

        // Filtering on a kind not present falls back to "all" and restores totals.
        model.filter = "backup"
        #expect(model.currentFilter == "all")
        #expect(model.visibleRows.map(\.id) == ["r1", "r2"])
        #expect(model.visibleTotals.count == 2)

        // Paging loads older rows and clears `more` when cursor ends.
        await model.loadOlder()
        #expect(model.rows?.map(\.id) == ["r1", "r2", "r3"])
        #expect(!model.more)

        // No further call once `more == false`.
        let countAfterDrain = engine.requests.count
        await model.loadOlder()
        #expect(engine.requests.count == countAfterDrain)
    }

    @Test func activityClockDayLabelsAndUTCMinute() {
        let now = Date(timeIntervalSince1970: 1_700_050_000)
        let todayEpoch = Int64(now.timeIntervalSince1970)
        let yesterdayEpoch = Int64(Calendar.current.date(byAdding: .day, value: -1, to: now)!.timeIntervalSince1970)
        let earlierEpoch = Int64(Calendar.current.date(byAdding: .day, value: -10, to: now)!.timeIntervalSince1970)

        #expect(ActivityClock.dayLabel(at: todayEpoch, now: now, today: "Today", yesterday: "Yesterday") == "Today")
        #expect(ActivityClock.dayLabel(at: yesterdayEpoch, now: now, today: "Today", yesterday: "Yesterday") == "Yesterday")
        let olderLabel = ActivityClock.dayLabel(at: earlierEpoch, now: now, today: "Today", yesterday: "Yesterday")
        #expect(!olderLabel.isEmpty)
        #expect(olderLabel != "Today")
        #expect(olderLabel != "Yesterday")

        #expect(ActivityClock.utcMinute(at: 0) == "1970-01-01 00:00")
        #expect(ActivityClock.utcMinute(at: 1_700_000_000) == "2023-11-14 22:13")
        #expect(!ActivityClock.clock(at: todayEpoch).isEmpty)
    }

    @Test func groupsRowsByConsecutiveDayLabel() async throws {
        let now = Date()
        let todayStart = Calendar.current.startOfDay(for: now)
        let todaySec = Int64(todayStart.addingTimeInterval(43_200).timeIntervalSince1970)
        let yesterdaySec = Int64(Calendar.current.date(byAdding: .day, value: -1, to: todayStart)!.addingTimeInterval(43_200).timeIntervalSince1970)

        let page = try pageJSON(entries: [
            (id: "a", at: todaySec, kind: "sync", summary: "A", position: "00003", cursor: "c3"),
            (id: "b", at: todaySec - 60, kind: "sync", summary: "B", position: "00002", cursor: "c2"),
            (id: "c", at: yesterdaySec, kind: "sync", summary: "C", position: "00001", cursor: "c1"),
        ])
        let engine = ScriptedActivityEngine(replies: [.success(page)])
        let model = ActivityHistoryModel(engine: engine, kindOrder: ["sync"], wording: wording)

        await model.load()

        let groups = model.groups
        #expect(groups.count == 2)
        #expect(groups[0].label == "Today")
        #expect(groups[0].rows.map(\.id) == ["a", "b"])
        #expect(groups[1].label == "Yesterday")
        #expect(groups[1].rows.map(\.id) == ["c"])
    }
}
