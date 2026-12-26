import XCTest
@testable import RightKitAudio

final class RightKitSoundOutcomeTests: XCTestCase {
    func testOnlyAnUnplayableFileIsAFailure() {
        XCTAssertTrue(RightKitOneShotSoundPlayer.isFailure("outcome=error detail=x"))
        XCTAssertFalse(RightKitOneShotSoundPlayer.isFailure("outcome=started"))
        XCTAssertFalse(RightKitOneShotSoundPlayer.isFailure("outcome=rejected"))
    }
}
