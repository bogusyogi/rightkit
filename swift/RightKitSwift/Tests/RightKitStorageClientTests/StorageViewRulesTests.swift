import XCTest

@testable import RightKitStorageClient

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
}
