import XCTest
@testable import RightKitAIUsage

final class UsageGaugeNamesTests: XCTestCase {
    func testExtraAccountsAndProfilesAreNumberedApart() {
        let names = RightKitUsageGaugeNames.numbered(
            [("a", false), ("a-work", false), ("x", true), ("a-home", false), ("y", true)], fixed: ["a": "main"])
        XCTAssertEqual(names, ["main", "profile0", "account0", "profile1", "account1"])
    }

    func testAProfileBelongsToItsProvider() {
        XCTAssertEqual(RightKitUsageGaugeNames.family(of: "a-work", in: ["a", "b"]), "a")
        XCTAssertNil(RightKitUsageGaugeNames.family(of: "ab", in: ["a", "b"]))
    }

    func testOnlyBlockedOrCriticalGaugesWarn() {
        func warning(blocked: Bool, current: Bool, used: Double) -> Int? {
            RightKitUsageWarning(name: "a", isBlocked: blocked, hasCurrentReading: current, usedFraction: used) {
                $0 >= 0.9
            }?.percent
        }
        XCTAssertEqual(warning(blocked: true, current: false, used: 0), 100)
        XCTAssertEqual(warning(blocked: false, current: true, used: 0.914), 91)
        XCTAssertNil(warning(blocked: false, current: false, used: 0.95))
        XCTAssertNil(warning(blocked: false, current: true, used: 0.5))
    }
    func testTheWorstWarningIsTheFullestOne() {
        let warnings = [("a", 0.92), ("b", 0.97), ("c", 0.95)].compactMap { name, used in
            RightKitUsageWarning(name: name, isBlocked: false, hasCurrentReading: true, usedFraction: used) { _ in true }
        }
        XCTAssertEqual(warnings.worst?.name, "b")
        XCTAssertEqual(RightKitUsageGaugeNames.role(ofWindow: "daily_pace"), "daily_pace")
    }
}
