#if os(macOS)
import XCTest
@testable import RightKitActionChannel

final class ActionDeliveryFailureTests: XCTestCase {
    func testTheDescriptionNamesTheApp() {
        let failure = ActionDeliveryFailure(.refused(.refused("sender")), appName: "Example")
        XCTAssertEqual(failure.errorDescription, "Example refused the action (sender)")
    }
}
#endif
