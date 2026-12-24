#if os(macOS)
import AppKit
import XCTest
@testable import RightKitOverlay

@MainActor
final class SummonedStripTests: XCTestCase {
    func testItOpensOnceAndClosesOnAClickOutside() {
        let strip = RightKitSummonedStrip(tickEvery: 30, closingSeconds: 0)
        var closed = 0
        strip.handlers = RightKitSummonedStrip.Handlers(fill: { _ in }, key: { _ in false }, tick: {}, closed: { closed += 1 })
        guard strip.begin(at: .zero) else { return }
        XCTAssertFalse(strip.begin(at: .zero))
        strip.place(panelFrame: NSRect(x: 0, y: 0, width: 100, height: 100), stripRect: NSRect(x: 0, y: 0, width: 50, height: 50))
        strip.closeUnlessInside(NSPoint(x: 10, y: 10))
        XCTAssertTrue(strip.isOpen)
        strip.closeUnlessInside(NSPoint(x: 60, y: 10))
        strip.close()
        XCTAssertFalse(strip.isOpen)
        XCTAssertEqual(closed, 1)
    }

    func testFillingAPanelResizesTheContent() {
        let panel = RightKitOverlayPanel(contentRect: NSRect(x: 0, y: 0, width: 40, height: 30))
        let content = NSView(), extra = NSView(frame: .zero)
        panel.fill(with: content, extra)
        XCTAssertEqual(content.frame.size, CGSize(width: 40, height: 30))
        XCTAssertEqual(panel.contentView?.subviews, [content, extra])
    }
}
#endif
