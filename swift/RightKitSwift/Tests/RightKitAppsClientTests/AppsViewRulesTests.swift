import XCTest
@testable import RightKitAppsClient

final class AppsViewRulesTests: XCTestCase {
    private func entry(_ path: String, _ size: Int64) -> AppsAPI.Entry {
        AppsAPI.Entry(
            name: path, path: path, bundleId: nil, version: nil, sizeBytes: size, lastUsed: nil, running: false,
            protectedReason: nil)
    }

    private func update(_ state: String, latest: String? = nil) -> AppsAPI.Update {
        AppsAPI.Update(
            path: "a", name: "a", bundleId: nil, installedVersion: nil, source: "s", state: state,
            latestVersion: latest, cask: nil, storeUrl: nil, reason: nil, checkedAt: 0)
    }

    private func state(_ apps: [AppsAPI.Entry], _ shown: [AppsAPI.Entry], _ refreshing: Bool, _ loaded: Bool) -> AppsListState {
        AppsListState(apps: apps, shown: shown, refreshing: refreshing, loaded: loaded, filtered: true)
    }

    func testAnEmptyListIsReadingUntilItIsReadAndNotRefreshing() {
        guard case .reading = state([], [], false, false) else { return XCTFail("not loaded is reading") }
        guard case .reading = state([], [], true, true) else { return XCTFail("refreshing is reading") }
        guard case .noApps = state([], [], false, true) else { return XCTFail("read and empty is no apps") }
    }

    func testListedAppsShowRowsOrNoMatch() {
        let apps = [entry("a", 10), entry("b", 0)]
        guard case .noMatch(true) = state(apps, [], false, true) else { return XCTFail("nothing shown is no match") }
        guard case .rows(let rows, let largest) = state(apps, apps, false, true) else { return XCTFail("rows") }
        XCTAssertEqual(rows.map(\.path), ["a", "b"])
        XCTAssertEqual(largest, 10)
        guard case .rows(_, let floor) = state(apps, [entry("b", 0)], false, true) else { return XCTFail("rows") }
        XCTAssertEqual(floor, 1)
        XCTAssertEqual(AppsRules.totalBytes(apps), 10)
    }

    func testAJobComesBeforeTheCheckedUpdate() {
        let job = AppsUpdateJob(state: .failed, message: "no")
        guard case .job(job) = AppsUpdateControl(update: update("available"), job: job) else { return XCTFail("job first") }
        guard case .available("2"?) = AppsUpdateControl(update: update("available", latest: "2"), job: nil) else {
            return XCTFail("available")
        }
        guard case .appStore = AppsUpdateControl(update: update("app_store"), job: nil) else { return XCTFail("store") }
        guard case .hidden = AppsUpdateControl(update: update("current"), job: nil) else { return XCTFail("current") }
        guard case .hidden = AppsUpdateControl(update: nil, job: nil) else { return XCTFail("nothing known") }
    }

    func testUninstallNeedsAPickAndNothingRunningOrLoading() {
        XCTAssertTrue(AppsRules.canUninstall(busy: false, loading: false, pickedCount: 1))
        XCTAssertFalse(AppsRules.canUninstall(busy: true, loading: false, pickedCount: 1))
        XCTAssertFalse(AppsRules.canUninstall(busy: false, loading: true, pickedCount: 1))
        XCTAssertFalse(AppsRules.canUninstall(busy: false, loading: false, pickedCount: 0))
    }
}
