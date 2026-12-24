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

    func testThePinFieldIsUpWhenAskedForAndAllowedOrNeededToEnrol() {
        func shows(_ showPin: Bool, helloOnly: Bool, enrol: Bool) -> Bool {
            OwnerUnlockModel.showsPinField(showPin: showPin, helloOnly: helloOnly, enrollNeeded: enrol)
        }
        XCTAssertTrue(shows(true, helloOnly: false, enrol: false))
        XCTAssertFalse(shows(true, helloOnly: true, enrol: false))
        XCTAssertTrue(shows(true, helloOnly: true, enrol: true))
        XCTAssertFalse(shows(false, helloOnly: false, enrol: true))
    }

    func testThePinEntryIsOfferedOnlyWhileTheFieldIsDown() {
        XCTAssertTrue(OwnerUnlockModel.offersPinEntry(offersPin: true, showPin: false))
        XCTAssertFalse(OwnerUnlockModel.offersPinEntry(offersPin: true, showPin: true))
        XCTAssertFalse(OwnerUnlockModel.offersPinEntry(offersPin: false, showPin: false))
    }

    func testThePinResetNeedsTheSystemCheckAndIsNotOfferedAgainOrToSystemOnly() {
        func offers(os: Bool, resetting: Bool = false, helloOnly: Bool = false) -> Bool {
            OwnerUnlockModel.offersPinReset(osAvailable: os, resetting: resetting, helloOnly: helloOnly)
        }
        XCTAssertTrue(offers(os: true))
        XCTAssertFalse(offers(os: false))
        XCTAssertFalse(offers(os: true, resetting: true))
        XCTAssertFalse(offers(os: true, helloOnly: true))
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
