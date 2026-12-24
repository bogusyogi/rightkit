import XCTest

@testable import RightKitStorageClient

final class StorageReadingsTests: XCTestCase {
    private func item(trashPath: String?, restored: Bool? = nil, interrupted: String? = nil) -> CleanupAPI.ActivityItem {
        CleanupAPI.ActivityItem(path: "/a", trashPath: trashPath, bytes: 1, restored: restored, interrupted: interrupted)
    }

    private func run(
        items: [CleanupAPI.ActivityItem] = [], skipped: Int? = nil, unknown: Int? = nil, recovered: Bool? = nil
    ) -> CleanupAPI.Activity {
        CleanupAPI.Activity(
            id: "1", at: 0, bytes: 0, items: items, skipped: skipped, unknown: unknown, recovered: recovered,
            freeSpace: nil)
    }

    func testWhatCanBeRestored() {
        XCTAssertEqual(item(trashPath: "/t", restored: true, interrupted: "x").state, .restored)
        XCTAssertEqual(item(trashPath: "/t", interrupted: "x").state, .unknown)
        XCTAssertEqual(item(trashPath: "/t").state, .inTrash)
        XCTAssertEqual(item(trashPath: nil).state, .notRestorable)
        XCTAssertTrue(run(items: [item(trashPath: "/t")]).canRestore)
        XCTAssertFalse(
            run(items: [item(trashPath: "/t", restored: true), item(trashPath: "/t", interrupted: "x")]).canRestore)
    }

    func testRunIssues() {
        XCTAssertNil(run(skipped: 0, unknown: 0, recovered: false).issues)
        XCTAssertNil(run().issues)
        XCTAssertEqual(run(skipped: 2).issues?.skipped, 2)
        XCTAssertEqual(run(unknown: 3).issues?.unknown, 3)
        XCTAssertEqual(run(recovered: true).issues?.interrupted, true)
    }

    func testFreeSpaceSign() {
        func change(_ before: Int64, _ after: Int64) -> CleanupFreeSpaceChange {
            CleanupAPI.VolumeFree(volume: "/", beforeAvailable: before, afterAvailable: after).freeSpaceChange
        }
        XCTAssertEqual(change(5, 5), .unchanged)
        XCTAssertEqual(change(5, 9), .gained(4))
        XCTAssertEqual(change(9, 5), .lost(4))
    }

    func testDriveState() {
        func card(disk: String?, status: String) -> StorageDriveCard {
            StorageDriveCard(
                mount: "/", disk: disk, model: nil, status: status, reachable: nil, latest: nil, history: [])
        }
        XCTAssertEqual(card(disk: nil, status: "unknown").state(toolAvailable: false), .unmatched)
        XCTAssertEqual(card(disk: "d", status: "unknown").state(toolAvailable: true), .unread)
        XCTAssertEqual(card(disk: "d", status: "unknown").state(toolAvailable: false), .toolMissing)
        XCTAssertEqual(card(disk: "d", status: "unavailable").state(toolAvailable: true), .unavailable(last: nil))
        XCTAssertEqual(card(disk: "d", status: "ok").state(toolAvailable: true), .noReading)
    }

    func testChartTrendAndShare() {
        XCTAssertNil(StorageTrend([]))
        let flat = StorageTrend([(at: 1, value: 5), (at: 1, value: 5)])
        XCTAssertEqual(flat?.top, 6)
        XCTAssertEqual(flat?.positions, [0, 0])
        XCTAssertNil(storageSharePercent(9, of: 1000))
        XCTAssertEqual(storageSharePercent(10, of: 1000), 1)
    }

    func testSnapshotChangeAndGain() {
        XCTAssertEqual(storageSnapshotChange(2, since: 5, dated: true), -3)
        XCTAssertNil(storageSnapshotChange(5, since: 5, dated: true))
        XCTAssertNil(storageSnapshotChange(2, since: 5, dated: false))
        XCTAssertEqual(StorageSnapshotGain(known: false, bytes: 0), .unknown)
        XCTAssertEqual(StorageSnapshotGain(known: true, bytes: 0), StorageSnapshotGain.none)
        XCTAssertEqual(StorageSnapshotGain(known: true, bytes: 7), .bytes(7))
    }

    func testUsageLevel() {
        XCTAssertEqual(StorageUsageLevel(usedFraction: 0.59), .ok)
        XCTAssertEqual(StorageUsageLevel(usedFraction: 0.6), .warn)
        XCTAssertEqual(StorageUsageLevel(usedFraction: 0.85), .bad)
    }
}
