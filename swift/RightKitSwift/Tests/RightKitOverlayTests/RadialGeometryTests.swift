#if os(macOS)
import XCTest
@testable import RightKitOverlay

final class RadialGeometryTests: XCTestCase {
    private let geometry = RightKitRadialGeometry(count: 4, outer: 104, reach: 0, margin: 18,
                                                  centreRadius: 30, bandOffset: 4)

    func testFirstWedgeIsStraightUp() {
        let centre = geometry.centre
        XCTAssertEqual(geometry.segment(at: CGPoint(x: centre.x, y: centre.y - 60)), 0)
        XCTAssertEqual(geometry.segment(at: CGPoint(x: centre.x + 60, y: centre.y)), 1)
        XCTAssertNil(geometry.segment(at: centre))
        XCTAssertTrue(geometry.isCentre(at: centre))
    }
}
#endif
