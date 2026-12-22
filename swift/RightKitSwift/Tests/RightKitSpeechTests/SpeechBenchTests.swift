#if DEBUG
import XCTest
@testable import RightKitSpeech

final class SpeechBenchTests: XCTestCase {
    func testLaunchArguments() {
        let options = SpeechBenchOptions(arguments: [
            "app", "--asr-bench", "--asr-bench-delay=5", "--asr-model", "m", "--compute-units",
        ])
        XCTAssertTrue(options.isBenchRequested)
        XCTAssertFalse(options.isComputePlanRequested)
        XCTAssertEqual(options.delaySeconds, 5)
        XCTAssertEqual(options.forcedModelID, "m")
        XCTAssertNil(options.forcedComputeUnits)
    }

    func testFragmentMatchingIgnoresCaseAndPunctuation() {
        XCTAssertEqual(
            SpeechBenchSupport.missingFragments(["long dictation", "seam"], in: "A LONG,  dictation test."),
            ["seam"])
    }
}
#endif
