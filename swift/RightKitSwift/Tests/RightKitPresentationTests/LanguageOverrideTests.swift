#if canImport(Darwin)
import XCTest
@testable import RightKitPresentation

@MainActor
final class LanguageOverrideTests: XCTestCase {
    func testAChoiceIsStoredAnnouncedAndRemoved() throws {
        let suite = "LanguageOverrideTests"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defaults.removePersistentDomain(forName: suite)
        let name = Notification.Name(suite)
        let language = RightKitLanguageOverride(bundle: .main, defaults: defaults, key: "language", didChange: name) {
            $0 == "de" ? Locale(identifier: "de") : nil
        }
        expectation(forNotification: name, object: nil).expectedFulfillmentCount = 2
        language.choose("de")
        XCTAssertEqual(language.locale.identifier, "de")
        XCTAssertEqual(defaults.string(forKey: "language"), "de")
        language.choose(nil)
        XCTAssertNil(defaults.string(forKey: "language"))
        XCTAssertEqual(language.locale, .current)
        waitForExpectations(timeout: 1)
    }
}
#endif
