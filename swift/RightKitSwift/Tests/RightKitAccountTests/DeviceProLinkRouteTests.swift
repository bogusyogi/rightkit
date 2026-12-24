import Foundation
import RightKitLicense
import XCTest
@testable import RightKitAccount

final class DeviceProLinkRouteTests: XCTestCase {
    func testTheDeclaredLicenceHostGivesTheDeviceRoutes() throws {
        let site = try XCTUnwrap(RightSuiteAPI.licenseSite("coderight"))
        let links = DeviceProLinkClient(
            site: site, app: "coderight", transport: URLSession.shared, windowsCodeRefused: { "\($0)" })
        XCTAssertEqual(
            links.windowsLinkURL.absoluteString,
            "https://coderight.cc/v1/pro/coderight/devices/windows-link/request")
        XCTAssertEqual(
            links.leaseRemoveURL.absoluteString, "https://coderight.cc/v1/pro/coderight/devices/lease/remove")
        XCTAssertEqual(
            RightSuiteAPI.licensesURL("coderight")?.absoluteString, "https://coderight.cc/v1/licenses")
        XCTAssertNil(RightSuiteAPI.licenseSite("nothing"))
    }
}
