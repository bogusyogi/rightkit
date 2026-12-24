#if os(macOS)
import CoreGraphics
import XCTest
@testable import RightKitDictationPill

final class StatusCapsuleTests: XCTestCase {
    func testStatusCapsuleFollowsItsLabelWithinTheHostWidths() {
        func width(_ text: CGFloat, maximum: CGFloat = .greatestFiniteMagnitude) -> CGFloat {
            RightKitPillStatusCapsule.size(
                textWidth: text, allowance: 49, minimumWidth: 82, maximumWidth: maximum, height: 32
            ).width
        }
        XCTAssertEqual(width(10), 82)
        XCTAssertEqual(width(100), 149)
        XCTAssertEqual(width(5000), 5049)
        XCTAssertEqual(width(500, maximum: 300), 300)
        XCTAssertEqual(
            RightKitPillStatusCapsule.size(textWidth: 0, allowance: 49, minimumWidth: 82, height: 32).height, 32)
    }
}
#endif
