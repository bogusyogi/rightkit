import XCTest
@testable import RightKitVaultProvider

final class PlatformAppGroupTests: XCTestCase {
    func testOnlyTheTeamPrefixedFormCarriesTheTeamID() {
        XCTAssertEqual(ProviderConfiguration.appGroupID("group.invalid.example", teamID: "TEAM", teamPrefixed: true),
                       "TEAM.group.invalid.example")
        XCTAssertEqual(ProviderConfiguration.appGroupID("group.invalid.example", teamID: "TEAM", teamPrefixed: false),
                       "group.invalid.example")
    }

    func testThisPlatformPicksItsOwnForm() {
        #if os(macOS)
        let expected = "TEAM.group.invalid.example"
        #else
        let expected = "group.invalid.example"
        #endif
        XCTAssertEqual(ProviderConfiguration.platformAppGroupID("group.invalid.example", teamID: "TEAM"), expected)
    }
}
