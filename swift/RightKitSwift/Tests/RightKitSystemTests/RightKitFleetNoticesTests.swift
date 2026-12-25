import XCTest
import RightKitSystem

@MainActor
private final class Surface: RightKitNoticeSurface {
    var canShowCards = true
    var noticeKey: String?
    var removed = 0

    func showNotice(_ notice: String, for duration: TimeInterval) -> Bool {
        noticeKey = notice
        return true
    }

    func removeNotice() {
        noticeKey = nil
        removed += 1
    }
}

@MainActor
final class RightKitFleetNoticesTests: XCTestCase {
    private func notices(_ surfaces: [Surface], hidden: Bool = false) -> RightKitFleetNotices<Surface> {
        RightKitFleetNotices(limit: 8, delay: 0, surfaces: { surfaces }, isHidden: { hidden }, key: { $0 })
    }

    func testANoticeShowsOnEverySurfaceAndIsWithdrawnByName() {
        let surfaces = [Surface(), Surface()]
        let fleet = notices(surfaces)
        XCTAssertTrue(fleet.offer("a", for: 1))
        XCTAssertEqual(surfaces.map { $0.noticeKey }, ["a", "a"])
        fleet.withdraw("b")
        XCTAssertEqual(surfaces.map { $0.removed }, [0, 0])
        fleet.withdraw("a")
        XCTAssertEqual(surfaces.map { $0.removed }, [1, 1])
    }

    func testAWaitingCardHoldsThePlaceUnlessTheSurfacesAreHidden() {
        let surface = Surface()
        let shown = notices([surface])
        shown.waitingCard(true) { _ in }
        XCTAssertFalse(shown.showNow("a", for: 1))
        let hidden = notices([surface], hidden: true)
        hidden.waitingCard(true) { _ in }
        XCTAssertTrue(hidden.showNow("a", for: 1))
    }

    func testACardNoSurfaceTookIsReported() {
        let fleet = notices([Surface()])
        XCTAssertFalse(fleet.insistingCard(true) { _ in false })
        XCTAssertFalse(fleet.showNow("a", for: 1))
        XCTAssertTrue(fleet.insistingCard(false) { _ in false })
        XCTAssertTrue(fleet.showNow("a", for: 1))
    }

    func testNothingIsTakenWithoutASurfaceThatShowsCards() {
        let surface = Surface()
        surface.canShowCards = false
        XCTAssertFalse(notices([surface]).offer("a", for: 1))
        XCTAssertNil(surface.noticeKey)
    }
}
