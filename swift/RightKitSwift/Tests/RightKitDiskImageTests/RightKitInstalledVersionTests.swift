#if os(macOS)
import XCTest
@testable import RightKitDiskImage

final class RightKitInstalledVersionTests: XCTestCase {
    private func copy(_ short: String?, _ build: String) -> DiskImageInstalledCopy {
        DiskImageInstalledCopy(url: URL(fileURLWithPath: "/a"),
                               version: DiskImageVersion(short: short, build: build))
    }

    func testTheFirstCopyWithAReleaseVersionWins() {
        XCTAssertEqual(DiskImageApp.installedVersion(of: [copy(nil, "1"), copy("2", "3")])?.build, "3")
        XCTAssertEqual(DiskImageApp.installedVersion(of: [copy(nil, "1")])?.build, "1")
        XCTAssertNil(DiskImageApp.installedVersion(of: []))
    }
}
#endif
