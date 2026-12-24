import RightKitEngineClient
import XCTest

@testable import RightKitStorageClient

private final class ReportEngine: EngineClient, @unchecked Sendable {
    var report = Data()

    func call(
        _ method: String, params: Data, timeout: Duration?, onEvent: (@Sendable (Data) -> Void)?
    ) async throws -> Data { method == "cleanup_scan" ? report : Data("{}".utf8) }

    func subscribe(_ topics: [String]) -> AsyncThrowingStream<EngineEvent, Error> {
        AsyncThrowingStream { $0.finish() }
    }

    var lifecycle: AsyncStream<EngineLifecycle> { AsyncStream { $0.finish() } }
}

final class StorageViewRulesTests: XCTestCase {
    private func card(disk: String?, status: String) -> StorageDriveCard {
        StorageDriveCard(
            mount: "/", disk: disk, model: nil, status: status, reachable: nil, latest: nil, history: [])
    }

    private func folder(snapshot: Bool?) -> StorageFolder {
        StorageFolder(
            path: "/", root: "/", rows: [], total_children: nil, incomplete: nil, needs_access: nil, unread: nil,
            limited: nil, root_label: "/", scanned_at: 7, from_snapshot: snapshot, has_dates: nil)
    }

    func testDriveNoticesFollowTheCard() {
        XCTAssertEqual(card(disk: nil, status: "ok").notices(toolAvailable: false, onWindows: false), [.unmatched])
        XCTAssertEqual(
            card(disk: "d", status: "unavailable").notices(toolAvailable: false, onWindows: true),
            [.toolMissing, .unavailable(lastAt: nil)])
        XCTAssertEqual(card(disk: "d", status: "ok").notices(toolAvailable: true, onWindows: true), [])
    }

    func testAlertsAreThoseOfTheDriveUpToTheLimit() {
        let alerts = ["d", "e", "d", "d"].enumerated().map {
            StorageHealthAlert(id: "\($0.offset)", at: 0, disk: $0.element, kind: "k", message: "m")
        }
        XCTAssertEqual(card(disk: "d", status: "ok").recentAlerts(in: alerts, limit: 2).map(\.id), ["0", "2"])
    }

    func testATrendNeedsTwoPointsForALine() {
        XCTAssertEqual(StorageTrend([(at: 1, value: 1)])?.hasLine, false)
        XCTAssertEqual(StorageTrend([(at: 1, value: 1)])?.spansTime, false)
        let two = StorageTrend([(at: 1, value: 1), (at: 2, value: 1)])
        XCTAssertEqual(two?.hasLine, true)
        XCTAssertEqual(two?.spansTime, true)
    }

    func testAListIsCutUntilItIsOpened() {
        let closed = StorageCollapsedList([1, 2, 3], limit: 2, showAll: false)
        XCTAssertEqual(closed.shown, [1, 2])
        XCTAssertEqual(closed.extra, 1)
        XCTAssertTrue(closed.collapsible)
        XCTAssertEqual(StorageCollapsedList([1, 2, 3], limit: 2, showAll: true).shown, [1, 2, 3])
        XCTAssertFalse(StorageCollapsedList([1], limit: 2, showAll: false).collapsible)
    }

    func testFolderStates() {
        func states(
            hasFolder: Bool, opening: Bool = false, scanning: Bool = false, busy: Bool = false, listed: Int = 0,
            shown: Int = 0
        ) -> [StorageFolderState] {
            StorageFolderState.current(
                hasFolder: hasFolder, opening: opening, scanning: scanning, seconds: 3, busy: busy, searching: false,
                listed: listed, shown: shown)
        }
        XCTAssertEqual(states(hasFolder: false, opening: true, scanning: true), [.loading])
        XCTAssertEqual(states(hasFolder: false, scanning: true), [.scanning(seconds: 3)])
        XCTAssertEqual(states(hasFolder: true), [.empty(searching: false)])
        XCTAssertEqual(states(hasFolder: true, busy: true), [])
        XCTAssertEqual(states(hasFolder: true, listed: 2), [.noneMatchFilters])
        XCTAssertEqual(states(hasFolder: true, listed: 2, shown: 1), [])
    }

    func testScanStateAndHeadline() {
        XCTAssertEqual(StorageScanState(folder: folder(snapshot: nil), scanning: true, seconds: 1), .refreshing(since: 7))
        XCTAssertEqual(StorageScanState(folder: nil, scanning: true, seconds: 1), .scanning(seconds: 1))
        XCTAssertEqual(
            StorageScanState(folder: folder(snapshot: true), scanning: false, seconds: 0), .updated(at: 7, saved: true))
        XCTAssertEqual(StorageScanState(folder: nil, scanning: false, seconds: 0), .unscanned)
        XCTAssertEqual(StorageHeadline(hasReport: false, freeable: 5), .looking)
        XCTAssertEqual(StorageHeadline(hasReport: true, freeable: 5), .eligible(bytes: 5))
        XCTAssertEqual(StorageHeadline(hasReport: true, freeable: 0), .nothing)
    }

    @MainActor
    private func storageModel(_ engine: ReportEngine) -> StorageModel {
        StorageModel(
            engine: engine,
            host: StorageModelHost(
                switches: { nil }, writeClipboardText: { _ in }, chooseFolder: { _, _ in .cancelled },
                preloadImage: { _, _ in false }),
            copy: StorageModelCopy(
                compressed: { _ in "" }, previewUnreadable: "", previewUnsupported: "", copyFailed: { $0 },
                chooseDestination: { $0 }, movedToTrash: { _, _ in "" }, duplicatesMoved: { _, _, _ in "" }))
    }

    @MainActor
    func testClearingInBulkIsOfferedOnlyAboveOneSafeEligibleItem() async throws {
        func finding(_ id: String, risk: String, eligible: Bool = true) -> StorageFinding {
            StorageFinding(
                id: id, rule_id: "r", rule_name: nil, category: nil, name: id, path: "/\(id)", bytes: 1,
                apparent_bytes: nil, partial: false, risk: risk, eligible: eligible, preselected: nil, reason: "",
                action: "", dev: "1", ino: id)
        }
        let engine = ReportEngine()
        let model = storageModel(engine)
        func offered(_ findings: [StorageFinding]) async throws -> Bool {
            engine.report = try JSONEncoder().encode(
                StorageCleanupReport(
                    chrome_snapshots: nil, findings: findings, safe_bytes: 0, review_bytes: 0, scanned_at: 1))
            await model.refreshFindings()
            XCTAssertNil(model.findingsError)
            return model.offersClearSafe
        }
        let none = try await offered([])
        XCTAssertFalse(none)
        let one = try await offered([
            finding("a", risk: "safe"), finding("b", risk: "review"), finding("c", risk: "safe", eligible: false),
        ])
        XCTAssertFalse(one)
        let two = try await offered([finding("a", risk: "safe"), finding("b", risk: "safe")])
        XCTAssertTrue(two)
    }

    @MainActor
    func testOnlyOneMenuIsOpenAtATime() {
        let model = storageModel(ReportEngine())
        model.toggleVolumeMenu()
        XCTAssertTrue(model.volumeMenu)
        model.toggleFilterMenu(.kind)
        XCTAssertFalse(model.volumeMenu)
        XCTAssertEqual(model.filterMenu, .kind)
        model.toggleFilterMenu(.size)
        XCTAssertEqual(model.filterMenu, .size)
        model.toggleFilterMenu(.size)
        XCTAssertNil(model.filterMenu)
        model.toggleFilterMenu(.changed)
        model.toggleVolumeMenu()
        XCTAssertNil(model.filterMenu)
        XCTAssertTrue(model.volumeMenu)
        model.toggleVolumeMenu()
        XCTAssertFalse(model.volumeMenu)
    }

    func testAnUnreadDriveWithoutTheToolSaysOnlyThatItIsMissing() {
        let unread = card(disk: "d", status: "unknown")
        XCTAssertEqual(unread.state(toolAvailable: false), .toolMissing)
        XCTAssertEqual(unread.notices(toolAvailable: false, onWindows: false), [.toolMissing])
        XCTAssertEqual(unread.notices(toolAvailable: true, onWindows: false), [])
    }
}
