#if os(macOS)
import XCTest
@testable import RightKitDiskImage

final class DiskImageVersionTests: XCTestCase {
    func testNewerComparesNumericallyThenByBuild() {
        let nine = DiskImageVersion(short: "1.9", build: "5")
        let ten = DiskImageVersion(short: "1.10", build: "1")
        XCTAssertTrue(ten.isNewer(than: nine))
        XCTAssertTrue(DiskImageVersion(short: "1.9", build: "6").isNewer(than: nine))
        XCTAssertFalse(nine.isNewer(than: nine))
    }

    func testAnUnversionedCopyIsNeverTheSameRelease() {
        let none = DiskImageVersion(short: nil, build: nil)
        XCTAssertFalse(none.isSameRelease(as: none))
    }

    func testTheBuildIsNamedOnlyWhenTheShortVersionsMatch() {
        let a = DiskImageVersion(short: "2.0", build: "1")
        XCTAssertEqual(a.labelled(comparedWith: DiskImageVersion(short: "2.0", build: "2")), "2.0 (build 1)")
        XCTAssertEqual(a.labelled(comparedWith: DiskImageVersion(short: "2.1", build: "2")), "2.0")
    }
}
#endif
