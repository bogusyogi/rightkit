#if os(macOS)
import XCTest
@testable import RightKitApprovals

final class RightKitUnlockRulesTests: XCTestCase {
    func testTheOwnerCheckFallsBackToTheDefaultThenToBoth() {
        XCTAssertEqual(OwnerCheckPolicy.stored("pin", default: "hello"), .pin)
        XCTAssertEqual(OwnerCheckPolicy.stored("x", default: "hello"), .hello)
        XCTAssertEqual(OwnerCheckPolicy.stored(nil, default: "x"), .both)
    }

    func testTheHintNamesWhatIsMissing() {
        func hint(helloOnly: Bool = false, key: Bool, pin: Bool?, policy: OwnerCheckPolicy = .both) -> OwnerUnlockHint? {
            .of(helloOnly: helloOnly, keyAvailable: key, pinSet: pin, policy: policy)
        }
        XCTAssertEqual(hint(helloOnly: true, key: false, pin: false), .systemOnlyUnavailable)
        XCTAssertEqual(hint(key: false, pin: false), .needsPinToUnlock)
        XCTAssertEqual(hint(key: true, pin: false), .pinAlsoAllowed)
        XCTAssertNil(hint(key: true, pin: false, policy: .hello))
        XCTAssertNil(hint(key: false, pin: nil))
        XCTAssertNil(hint(key: true, pin: true))
    }

    @MainActor
    func testAWaitUnderAMinuteHasNoMinutes() {
        func waited(_ seconds: Int) -> Int? {
            RemoteApprovalWatch.Waiting(id: "a", summary: "", requester: "", ageSeconds: seconds).waitedMinutes
        }
        XCTAssertNil(waited(59))
        XCTAssertEqual(waited(60), 1)
        XCTAssertEqual(waited(5400), 90)
    }
}
#endif
