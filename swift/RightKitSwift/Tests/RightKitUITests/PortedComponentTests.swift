import XCTest
@testable import RightKitUI

final class PortedComponentTests: XCTestCase {
    func testEqualGapSharesTheFreeWidthAndNeverGoesNegative() {
        XCTAssertEqual(RightKitEqualGapLayout.gap(containerWidth: 96, itemWidths: [25, 41]), 10)
        XCTAssertEqual(RightKitEqualGapLayout.gap(containerWidth: 10, itemWidths: [25, 41]), 0)
    }

    func testFlowWrapsWhenTheNextItemDoesNotFit() {
        let item = CGSize(width: 40, height: 10)
        let result = RightKitFlowLayout.arrange(sizes: [item, item, item], width: 100, spacing: 8)
        XCTAssertEqual(result.origins, [CGPoint(x: 0, y: 0), CGPoint(x: 48, y: 0), CGPoint(x: 0, y: 18)])
        XCTAssertEqual(result.size, CGSize(width: 100, height: 28))
        XCTAssertEqual(RightKitFlowLayout.arrange(sizes: [], width: 0, spacing: 8).size, CGSize(width: 1, height: 0))
    }

    func testHapticCuesKeepTheirCallOrder() {
        let haptics = RightKitHapticIntensities(recordStarted: 0.9, recordStopped: 0.7)
        XCTAssertEqual(haptics.steps(for: .tap), [.impact(nil), .prepareImpact])
        XCTAssertEqual(haptics.steps(for: .recordStarted), [.impact(0.9), .prepareImpact])
        XCTAssertEqual(haptics.steps(for: .recordStopped), [.impact(0.7), .prepareImpact, .success])
        XCTAssertEqual(haptics.steps(for: .completed), [.success, .prepareNotification])
        XCTAssertEqual(haptics.steps(for: .cancelled), [.warning, .prepareNotification])
    }

    @MainActor
    func testToastClearsItselfAndANewerMessageRestartsTheClock() async throws {
        let toast = RightKitToast(kind: 0)
        toast.present("first", kind: 1, duration: 0.05)
        toast.present("second", kind: 2, duration: 5)
        try await Task.sleep(nanoseconds: 200_000_000)
        XCTAssertEqual(toast.message, "second")
        XCTAssertEqual(toast.kind, 2)
        toast.present("third", kind: 0, duration: 0.01)
        try await Task.sleep(nanoseconds: 500_000_000)
        XCTAssertEqual(toast.message, "")
    }

    func testLevelBarBufferReportsOnlyChanges() {
        var buffer = RightKitLevelBarBuffer(count: 2, reducedMotionHeight: 0.2)
        XCTAssertFalse(buffer.clear())
        XCTAssertFalse(buffer.advance(reduceMotion: false) { _ in nil })
        XCTAssertTrue(buffer.advance(reduceMotion: false) { _ in [1, 1] })
        XCTAssertTrue(buffer.advance(reduceMotion: true) { _ in nil })
        XCTAssertEqual(buffer.bars, [0.2, 0.2])
        XCTAssertFalse(buffer.advance(reduceMotion: true) { _ in nil })
        XCTAssertTrue(buffer.clear())
        XCTAssertEqual(buffer.bars, [0, 0])
    }

    func testBrandFontNameFallsBackWhenNoneIsGiven() {
        XCTAssertEqual(RightKitBrandFont.name([nil, "Body-Regular"]), "Body-Regular")
        XCTAssertNil(RightKitBrandFont.name([nil, nil]))
        XCTAssertNil(RightKitBrandFont.name([""]))
    }
}
