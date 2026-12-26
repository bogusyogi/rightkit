#if os(macOS)
import XCTest

import RightKitAIUsage
@testable import RightKitSystem

final class HostSystemRowsTests: XCTestCase {
    func testPressureBandsAndTheLeadingWindow() {
        XCTAssertEqual(RightKitHostStats.Pressure.warning.band, .watch)
        XCTAssertNil(RightKitHostStats.Pressure.unknown.band)
        XCTAssertEqual(UsageSnapshot.leading(base: "a", preferred: "b").headline, "b")
        XCTAssertEqual(UsageSnapshot.leading(base: "a", preferred: "b").weekly, "a")
        XCTAssertEqual(UsageSnapshot.leading(base: "a", preferred: nil).headline, "a")
        XCTAssertNil(UsageSnapshot.leading(base: "a", preferred: nil).weekly)
    }

    func testVolumeWindows() throws {
        let volume = RightKitVolume(
            id: "v", name: "Disk", total: 100, free: 25, reclaimable: 5, device: "disk1",
            mount: URL(fileURLWithPath: "/"), isInternal: true, isStartup: true)
        let roles = try XCTUnwrap(RightKitVolumeRoles([volume]))
        XCTAssertEqual(roles.drives.map(\.device), ["disk1"])
        let windows = roles.windows(
            id: { "d:" + $0.id }, reclaimID: { "r:" + $0 }, temperatures: ["disk1": "30"],
            detail: { "\($0.free)" }, reclaimDetail: { "\($0)" })
        XCTAssertEqual(windows.map(\.id), ["d:v", "r:d:v"])
        XCTAssertEqual(windows.map(\.detail), ["25", "5"])
        XCTAssertEqual(windows[0].usedFraction, 0.75)
        XCTAssertEqual(windows[0].trailingText, "30")
    }
}
#endif
