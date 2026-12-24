#if os(macOS)
import XCTest
import SwiftUI
import RightKitUI

final class TextMetricsTests: XCTestCase {
    func testWrappedTextIsTallerThanOneLine() {
        let line = RightKitTextMetrics.lineHeight(size: 12, weight: .regular)
        let text = "one two three four five six seven eight nine ten"
        let wide = RightKitTextMetrics.advance(of: text, size: 12, weight: .regular)
        XCTAssertGreaterThan(wide, 100)
        XCTAssertGreaterThan(RightKitTextMetrics.wrappedHeight(of: text, size: 12, weight: .regular, width: 100), line)
        XCTAssertEqual(RightKitTextMetrics.font(size: 12, weight: .bold).pointSize, 12)
    }
}
#endif
