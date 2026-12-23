import XCTest
@testable import RightKitSpeech

private final class Log: @unchecked Sendable {
    var begun = 0
    var ended: [Int] = []
    var expire: (@Sendable () -> Void)?
}

final class BackgroundTaskKeeperTests: XCTestCase {
    func testNestedWorkSharesOneTaskThatEndsOnce() {
        let log = Log()
        let keeper = BackgroundTaskKeeper(
            invalidIdentifier: 0,
            begin: { _, expire in log.begun += 1; log.expire = expire; return log.begun },
            end: { log.ended.append($0) }
        )
        let first = keeper.beginBackgroundTask(named: "a")
        XCTAssertEqual(keeper.beginBackgroundTask(named: "b"), first)
        log.expire?()
        keeper.endBackgroundTask(first)
        XCTAssertEqual(log.ended, [first])
    }

    func testModelActionsNeedEntitlementAndAnOpenPhase() {
        XCTAssertFalse(ModelSetupActions.canPrepare(.missing, requiresEntitlement: true, isEntitled: false))
        XCTAssertTrue(ModelSetupActions.canPrepare(.missing, requiresEntitlement: false, isEntitled: false))
        XCTAssertFalse(ModelSetupActions.canPrepare(.ready, requiresEntitlement: false, isEntitled: true))
        XCTAssertFalse(ModelSetupActions.canRemove(.downloading))
        XCTAssertTrue(ModelSetupActions.isLocked(requiresEntitlement: true, isEntitled: false))
        XCTAssertFalse(ModelSetupActions.isLocked(requiresEntitlement: true, isEntitled: true))
        XCTAssertFalse(ModelSetupActions.isLocked(requiresEntitlement: false, isEntitled: false))
    }
}
