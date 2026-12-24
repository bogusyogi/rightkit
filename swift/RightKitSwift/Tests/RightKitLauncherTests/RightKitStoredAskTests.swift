#if os(macOS)
import XCTest
@testable import RightKitLauncher

final class RightKitStoredAskTests: XCTestCase {
    private func options(ask: String, webSearch: Bool = true) -> RightKitLauncherOptions {
        RightKitLauncherOptions(currency: false, dictionary: true, shortcuts: true, calculator: true,
                                storedAsk: ask, offValue: "none", handoffValue: "away",
                                webSearch: webSearch, webEngine: .google)
    }

    func testTheStoredAskTargetIsOffHandedOffOrHere() {
        XCTAssertEqual(options(ask: "none").ask, .off)
        XCTAssertEqual(options(ask: "away").ask, .handoff)
        XCTAssertEqual(options(ask: "here").ask, .here)
        XCTAssertEqual(options(ask: "anything").ask, .here)
    }

    func testWebSearchOffMeansNoEngine() {
        XCTAssertEqual(options(ask: "here").webEngine, .google)
        XCTAssertNil(options(ask: "here", webSearch: false).webEngine)
    }
}
#endif
