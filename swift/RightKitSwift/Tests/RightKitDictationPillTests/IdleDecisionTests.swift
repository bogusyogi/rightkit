#if os(macOS)
import XCTest
@testable import RightKitDictationPill

@MainActor
final class IdleDecisionTests: XCTestCase {
    func testAHintKeepsAHoveredPillClosedButACardDoesNot() {
        func expands(hovered: Bool = true, hint: Bool = false, clip: Bool = false, launch: Bool = false) -> Bool {
            RightKitPillModel.expands(
                mode: .idle, hovered: hovered, hintShowing: hint, clipboardVisible: clip, launchExpanded: launch)
        }
        XCTAssertTrue(expands())
        XCTAssertFalse(expands(hovered: false))
        XCTAssertFalse(expands(hint: true))
        XCTAssertTrue(expands(hint: true, clip: true))
        XCTAssertTrue(expands(hovered: false, launch: true))
    }

    func testOnlyACancelledStatusIsCancelled() {
        XCTAssertTrue(RightKitPillModel.isCancelled(mode: .status, label: "cancelled", cancelledLabel: "Cancelled"))
        XCTAssertFalse(RightKitPillModel.isCancelled(mode: .error, label: "Cancelled", cancelledLabel: "Cancelled"))
    }

    func testClipContentFollowsLoadThenItemsThenMode() {
        XCTAssertEqual(RightKitPillClipboardContent(loaded: false, mode: .single, items: []), .loading)
        XCTAssertEqual(RightKitPillClipboardContent(loaded: true, mode: .recent, items: []), .empty)
    }

    func testCardWidthIsHeldBetweenItsLimits() {
        func width(_ count: Int) -> CGFloat {
            RightKitPillClipDraft(text: String(repeating: "a", count: count))
                .cardWidth(minimum: 220, maximum: 460, perCharacter: 6.7, padding: 20)
        }
        XCTAssertEqual(width(0), 220)
        XCTAssertEqual(width(40), 288, accuracy: 0.001)
        XCTAssertEqual(width(100), 460)
    }

    func testIntroPeaksWhereAsked() {
        XCTAssertEqual(RightKitPillIntro.peaked(progress: 0, peak: 0.45), 0)
        XCTAssertEqual(RightKitPillIntro.peaked(progress: 0.45, peak: 0.45), 1, accuracy: 1e-12)
        XCTAssertEqual(RightKitPillIntro.peaked(progress: 2, peak: 0.45), 0, accuracy: 1e-12)
    }

    func testStandardKindsAndStallActionNumbers() {
        XCTAssertEqual(RightKitPillWireKinds.standard.event(kind: 0, level: 0, label: nil), .hide)
        XCTAssertEqual(RightKitPillWireKinds.standard.event(kind: 5, level: 0, label: nil), .statusDone)
        XCTAssertEqual(RightKitPillStallAction.allCases.map(\.rawValue), [0, 1, 2, 3])
    }
}
#endif
