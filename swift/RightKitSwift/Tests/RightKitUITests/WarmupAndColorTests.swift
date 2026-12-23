#if os(macOS)
import AppKit
import XCTest
@testable import RightKitUI

@MainActor
final class WarmupAndColorTests: XCTestCase {
    func testWarmupWaitsForTheFontAndRunsOnce() {
        let missing = RightKitFontWarmup(fontName: "no-such-font", size: 12, sample: "0") { _ in }
        XCTAssertFalse(missing.prepare())
        let present = RightKitFontWarmup(fontName: "Helvetica", size: 12, sample: "0") { _ in }
        XCTAssertTrue(present.prepare())
        XCTAssertFalse(present.prepare())
    }

    func testWidthLimitLooksAtEveryLine() {
        let font = NSFont.systemFont(ofSize: 12)
        XCTAssertFalse(RightKitTextMetrics.anyWider(than: 500, [("a", font)]))
        XCTAssertTrue(RightKitTextMetrics.anyWider(than: 20, [("a", font), (String(repeating: "w", count: 40), font)]))
    }
}
#endif
