import XCTest
@testable import RightKitSpeech

final class ModelSetupStepTests: XCTestCase {
    func testEveryPhaseOffersOneAction() {
        XCTAssertEqual(ModelPhase.missing.stepAction, .download)
        XCTAssertEqual(ModelPhase.downloading.stepAction, .cancel)
        XCTAssertEqual(ModelPhase.validating.stepAction, .cancel)
        XCTAssertEqual(ModelPhase.failed.stepAction, .retry)
        XCTAssertEqual(ModelPhase.ready.stepAction, .proceed)
        XCTAssertEqual(ModelPhase.downloaded.stepAction, .finishPreparing)
        XCTAssertEqual(ModelPhase.installed.stepAction, .finishPreparing)
    }
}
