import Foundation
import XCTest
@testable import RightKitUpdate

final class ReleaseChangelogTests: XCTestCase {
    func testComparesDottedVersionsOfUnequalLength() {
        XCTAssertEqual(ReleaseChangelog.compareVersions("1.2", "1.2.0"), .orderedSame)
        XCTAssertEqual(ReleaseChangelog.compareVersions("1.2.0.1", "1.2"), .orderedDescending)
        XCTAssertEqual(ReleaseChangelog.compareVersions("1.9", "1.10"), .orderedAscending)
    }

    func testEmptyCacheReadsAsNoEntries() throws {
        let url = try XCTUnwrap(URL(string: "https://example.invalid/changelog.json"))
        let changelog = ReleaseChangelog(url: url, cacheKey: "rightkit.tests.changelog",
                                         defaultsSuiteName: "rightkit.tests.changelog.\(UUID().uuidString)")
        XCTAssertEqual(changelog.cached, [])
    }
}
