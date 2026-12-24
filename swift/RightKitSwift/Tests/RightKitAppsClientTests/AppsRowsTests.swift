import XCTest
@testable import RightKitAppsClient

final class AppsRowsTests: XCTestCase {
    func testStartupItemsOfAScopeKeepOrderAndUniqueIds() {
        func item(_ scope: String) -> AppsAPI.StartupItem {
            AppsAPI.StartupItem(
                name: "a", kind: "k", scope: scope, path: nil, program: nil, enabled: nil, vendor: nil)
        }
        let report = AppsAPI.StartupReport(rows: [item("user"), item("system"), item("user")], notes: [])
        XCTAssertEqual(report.items(in: "user").map(\.id), ["user:k:a:0", "user:k:a:2"])
        XCTAssertTrue(report.items(in: "other").isEmpty)
    }
}
