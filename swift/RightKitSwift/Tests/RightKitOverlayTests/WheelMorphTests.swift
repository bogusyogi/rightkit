#if os(macOS)
import XCTest
@testable import RightKitOverlay

final class WheelMorphTests: XCTestCase {
    func testOpeningEndsInPlaceAndClosingEndsGathered() {
        let morph = RightKitWheelMorph()
        XCTAssertEqual(morph.q(index: 0, count: 6, t: 1, closing: false), 0, accuracy: 0.0001)
        XCTAssertEqual(morph.q(index: 0, count: 6, t: 1, closing: true), 0, accuracy: 0.0001)
        XCTAssertEqual(morph.q(index: 0, count: 6, t: 0, closing: false), 1, accuracy: 0.0001)
        XCTAssertEqual(morph.core(t: 1, closing: false), 30, accuracy: 0.0001)
    }
}
#endif
