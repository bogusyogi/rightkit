#if os(macOS)
import XCTest
@testable import RightKitSystem

final class RightKitLoginRefusalTests: XCTestCase {
    func testARefusalForTheWrongPathCarriesNoSystemError() {
        let refusal = RightKitLoginItem.refusal(setting: true, onlyFrom: "/nowhere/A.app")
        XCTAssertNotNil(refusal)
        XCTAssertNil(refusal?.systemError)
    }
}
#endif
