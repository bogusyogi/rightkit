#if os(macOS)
import AppKit
import SwiftUI
import XCTest
@testable import RightKitVaultProvider

@available(macOS 14.0, *)
private final class BareController: VaultProviderController {
    // No nib in a test process.
    override func loadView() { view = NSView(frame: NSRect(x: 0, y: 0, width: 100, height: 100)) }
}

@available(macOS 14.0, *)
final class VaultProviderEmbedTests: XCTestCase {
    @MainActor
    func testEachEmbedReplacesTheLastViewAndOnlyAPassedSizeIsApplied() {
        let controller = BareController(nibName: nil, bundle: nil)
        controller.embed(Text(verbatim: "one"), macOSContentSize: CGSize(width: 360, height: 240))
        controller.embed(Text(verbatim: "two"))
        XCTAssertEqual(controller.children.count, 1)
        XCTAssertEqual(controller.view.subviews.count, 1)
        XCTAssertEqual(controller.preferredContentSize, CGSize(width: 360, height: 240))
    }
}
#endif
