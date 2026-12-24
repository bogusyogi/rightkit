#if os(macOS)
import XCTest
@testable import RightKitOverlay

@MainActor
final class FoldingOverlayTests: XCTestCase {
    private final class Host: RightKitFoldingOverlayHost {
        var isOpen = false
        var hasPanel = true
        var holdsCard = false
        var showsNotice = false
        var isNoticeHeld = false
        var givesWay = false
        var isPointerOverBar = false
        var isPointerOverCard = false
        var foldLead: TimeInterval = 0
        var isTucked = false
        var isOnScreen = true

        func setOpen(_ open: Bool, animated: Bool) { isOpen = open }
        func setTucked(_ tucked: Bool) { isTucked = tucked }
        func setOnScreen(_ onScreen: Bool) { isOnScreen = onScreen }
        func givesWayChanged(_ givesWay: Bool) {}
        func removeNotice() { showsNotice = false }
    }

    private let host = Host()

    private func make() -> RightKitFoldingOverlay {
        let folding = RightKitFoldingOverlay(timing: .init(
            foldAfter: 0.01, hideAfter: 0.01, hideSettles: 0.01, leastNotice: 0.01, focusGrace: 1))
        folding.host = host
        return folding
    }

    private func settle() async throws { try await Task.sleep(nanoseconds: 150_000_000) }

    func testFoldsAfterTheGraceUnlessAlwaysOpen() async throws {
        let folding = make()
        XCTAssertTrue(folding.open())
        XCTAssertFalse(folding.open())
        folding.foldSoon()
        XCTAssertTrue(host.isOpen && host.isTucked)
        try await settle()
        XCTAssertFalse(host.isOpen)

        folding.set(.always)
        folding.foldSoon()
        XCTAssertFalse(folding.isFolding)
        host.givesWay = true
        folding.foldSoon()
        XCTAssertTrue(folding.isFolding)
    }

    func testComingBackCallsTheFoldOff() async throws {
        let folding = make()
        folding.open()
        folding.foldSoon()
        folding.open()
        try await settle()
        XCTAssertTrue(host.isOpen)
        XCTAssertFalse(host.isTucked)
    }

    func testFullScreenFoldsUnlessThePointerIsOnTheBar() {
        let folding = make()
        folding.set(.always)
        host.givesWay = true
        host.isPointerOverBar = true
        folding.fullScreenChanged()
        XCTAssertTrue(host.isOpen && folding.hasGivenWay)
        host.isPointerOverBar = false
        folding.fullScreenChanged()
        XCTAssertFalse(host.isOpen)
        host.givesWay = false
        folding.fullScreenChanged()
        XCTAssertTrue(host.isOpen)
    }

    func testAPeekShowsAHiddenOverlayAndHidesItAgain() async throws {
        let folding = make()
        folding.set(.hidden)
        XCTAssertFalse(folding.peek(for: 0.01, evenWhenHidden: false))
        XCTAssertTrue(folding.peek(for: 0.01, focusing: 7))
        XCTAssertTrue(host.isOpen && host.isOnScreen)
        XCTAssertEqual(folding.takeFocus(), 7)
        XCTAssertNil(folding.takeFocus())
        try await settle()
        XCTAssertFalse(host.isOpen || host.isOnScreen)
    }

    func testAHeldNoticeStaysUntilItIsLetGo() async throws {
        let folding = make()
        host.showsNotice = true
        folding.showNotice(for: 0.05)
        folding.holdNotice(true, byTool: true)
        try await settle()
        XCTAssertTrue(host.showsNotice && host.isOpen)
        folding.holdNotice(false, byTool: false)
        try await settle()
        XCTAssertFalse(host.showsNotice)
    }
}
#endif
