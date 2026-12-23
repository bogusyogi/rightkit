import XCTest
@testable import RightKitUI

final class PointerRegionAndGapTests: XCTestCase {
    func testCompactRecordingLayoutUsesThreeEqualGapsWithoutChangingCapsuleWidth() {
        let containerWidth: CGFloat = 96
        let barWidth: CGFloat = 25
        let timerWidth: CGFloat = 32.67
        let gap = RightKitEqualGapLayout.gap(containerWidth: containerWidth, itemWidths: [barWidth, timerWidth])

        let trailingGap = containerWidth - gap - barWidth - gap - timerWidth
        XCTAssertEqual(gap, 12.776, accuracy: 0.001)
        XCTAssertEqual(trailingGap, gap, accuracy: 0.001)
    }

    #if os(macOS)
    @MainActor
    func testHoverRegionsCarryNativeTooltips() {
        let view = RightKitHoverView(onChange: { _ in }, tooltip: "Stop and send")

        XCTAssertEqual(view.toolTip, "Stop and send")
    }
    #endif
}
