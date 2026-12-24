#if os(macOS)
import XCTest
import AppKit
import RightKitOverlay

@MainActor
private final class Island: RightKitIslandPointerHost {
    var isOpen = false
    var hasPanel = true
    var holdsCard = false
    var showsNotice = false
    var isNoticeHeld = false
    var givesWay = false
    var isPointerOverBar = false
    var isPointerOverCard = false
    var foldLead: TimeInterval = 0
    var onScreen = true
    var opened = 0
    var removed = 0

    var pointerOnPanel: (at: CGPoint, panel: CGSize)?
    var ignoresMouse = true
    var hoveredCell: Int?
    var showsHoverCards = true
    var isCarried = false
    var isMinimized = false
    var minimizePreview: Bool?
    var covered: Set<RightKitIslandArea> = []
    var marks: Set<RightKitIslandMark> = []
    var reported: [Bool] = []
    var refreshes = 0

    func setOpen(_ open: Bool, animated: Bool) { isOpen = open }
    func setTucked(_ tucked: Bool) {}
    func setOnScreen(_ onScreen: Bool) { self.onScreen = onScreen }
    func givesWayChanged(_ givesWay: Bool) {}
    func removeNotice() { removed += 1 }
    func covers(_ area: RightKitIslandArea, _ point: CGPoint) -> Bool { covered.contains(area) }
    func hoverCell(at point: CGPoint) -> Int? { 2 }
    func isMarked(_ mark: RightKitIslandMark) -> Bool { marks.contains(mark) }
    func mark(_ mark: RightKitIslandMark, _ on: Bool) { if on { marks.insert(mark) } else { marks.remove(mark) } }
    func hover(_ cell: Int?) { hoveredCell = cell }
    func openFolding() { opened += 1; isOpen = true }
    func refreshHitAreas() { refreshes += 1 }
    func minimizedChanged(_ minimized: Bool) { reported.append(minimized) }
}

@MainActor
private final class Drawn {
    var card: Int?
}

@MainActor
final class IslandTests: XCTestCase {
    private func makeFolding(_ island: Island) -> RightKitFoldingOverlay {
        let folding = RightKitFoldingOverlay(timing: .init(
            foldAfter: 0.25, hideAfter: 0.3, hideSettles: 0.45, leastNotice: 0.5, focusGrace: 2))
        folding.host = island
        return folding
    }

    private func pointer(_ island: Island) -> RightKitIslandPointer {
        let pointer = RightKitIslandPointer(folding: makeFolding(island), cursor: RightKitPushedCursor { _ in },
                                            hoverGrace: 0.12, previewDwell: 0.25, pollActive: 0.3, pollIdle: 1)
        pointer.host = island
        return pointer
    }

    func testAPointerOffAFoldedIslandDoesNotOpenIt() {
        let island = Island()
        island.pointerOnPanel = (CGPoint(x: -5, y: 0), CGSize(width: 100, height: 40))
        pointer(island).moved()
        XCTAssertEqual(island.opened, 0)
    }

    func testAPointerOnTheBodyOpensAndHovers() {
        let island = Island()
        island.pointerOnPanel = (CGPoint(x: 5, y: 5), CGSize(width: 100, height: 40))
        island.covered = [.live, .body]
        pointer(island).moved()
        XCTAssertEqual(island.opened, 1)
        XCTAssertEqual(island.hoveredCell, 2)
        XCTAssertTrue(island.marks.isEmpty)
    }

    func testAMinimizePressReportsTheNewState() {
        let island = Island()
        island.minimizePreview = true
        pointer(island).pressMinimize()
        XCTAssertTrue(island.isMinimized)
        XCTAssertNil(island.minimizePreview)
        XCTAssertEqual(island.reported, [true])
    }

    func testHitAreas() {
        let body = CGRect(x: 10, y: 0, width: 50, height: 20)
        let handle = CGRect(x: 60, y: 0, width: 10, height: 20)
        XCTAssertEqual(RightKitIslandHitAreas.live(isOpen: false, resting: handle, body: body, minimize: nil, handle: nil),
                       handle)
        XCTAssertEqual(RightKitIslandHitAreas.live(isOpen: true, resting: .zero, body: body, minimize: nil, handle: handle),
                       body.union(handle))
        XCTAssertEqual(RightKitIslandHitAreas.clipped(handle, toPanel: CGSize(width: 40, height: 40)), .zero)
        XCTAssertEqual(RightKitIslandHitAreas.cell(at: 31, count: 3, pitch: 20) { CGFloat($0) * 20 + 10 }, 1)
        XCTAssertNil(RightKitIslandHitAreas.cell(at: 90, count: 3, pitch: 20) { CGFloat($0) * 20 + 10 })
        let span = RightKitHangingCardSpan(size: CGSize(width: 200, height: 80), isVertical: true,
                                           inset: 30, lead: 12) { _ in 100 }
        XCTAssertEqual(span, RightKitHangingCardSpan(size: CGSize(width: 80, height: 200), isVertical: false,
                                                     inset: 30, lead: 12) { _ in 100 })
        XCTAssertEqual(span.along, 60)
        XCTAssertEqual(span.depth, 212)
    }

    func testOneCardAtATime() {
        typealias Choice = RightKitIslandCardChoice<Int, Int, Int, Int>
        func pick(isOpen: Bool = true, update: Int? = nil, notice: Int? = nil, isHovering: Bool = false) -> Choice? {
            Choice.pick(isOpen: isOpen, update: update, install: nil, notice: notice, isHovering: isHovering) { 4 }
        }
        XCTAssertNil(pick(isOpen: false, update: 1))
        if case .update(_)? = pick(update: 1, notice: 3) {} else { XCTFail() }
        if case .notice(_)? = pick(notice: 3) {} else { XCTFail() }
        if case .hover(_)? = pick(notice: 3, isHovering: true) {} else { XCTFail() }
    }

    private func card(_ presence: RightKitOfferedCard<Int>.Presence, _ island: Island,
                      _ folding: RightKitFoldingOverlay, _ drawn: Drawn) -> RightKitOfferedCard<Int> {
        RightKitOfferedCard(presence, folding: folding, current: { drawn.card }, put: { drawn.card = $0 },
                            remove: { drawn.card = nil }, arrived: {}, changed: {}, left: {})
    }

    func testAHiddenIslandKeepsAWaitingCardBack() {
        let island = Island()
        let folding = makeFolding(island)
        let drawn = Drawn()
        let offered = card(.waitsWhileHidden, island, folding, drawn)
        offered.offer(7)
        XCTAssertEqual(drawn.card, 7)
        offered.follow(.hidden) { folding.set(.hidden) }
        XCTAssertNil(drawn.card)
        offered.follow(.onHover) { folding.set(.onHover) }
        XCTAssertEqual(drawn.card, 7)
    }

    func testACardThatComesOnScreenIsRefusedWithoutAPanel() {
        let island = Island()
        island.hasPanel = false
        let folding = makeFolding(island)
        let drawn = Drawn()
        XCTAssertFalse(card(.comesOnScreen, island, folding, drawn).offer(1))
        XCTAssertNil(drawn.card)
    }

    func testANoticeNeedsAPanel() {
        let island = Island()
        island.hasPanel = false
        var put = false
        XCTAssertFalse(makeFolding(island).putNotice(for: 1, heldByTool: { false }) { put = true })
        XCTAssertFalse(put)
    }

    func testAStagedCardIsDrawnUntilItHasLeft() {
        let staged = RightKitStagedCard<Int>(entrance: 0)
        var left: (@MainActor () -> Void)?
        staged.sync(1, place: { _ in }, retarget: { _ in }, enter: {}, leave: { left = $0 })
        staged.sync(nil, place: { _ in }, retarget: { _ in }, enter: {}, leave: { left = $0 })
        XCTAssertEqual(staged.drawn(nil), 1)
        left?()
        XCTAssertNil(staged.drawn(nil))
    }
}
#endif
