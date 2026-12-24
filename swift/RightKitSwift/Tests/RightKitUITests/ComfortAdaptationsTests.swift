import SwiftUI
import XCTest
@testable import RightKitUI

final class ComfortAdaptationsTests: XCTestCase {
    func testLargerTextNeverShrinksTheDeviceSize() {
        XCTAssertEqual(ComfortAdaptations.textSize(system: .medium, larger: true), .xxxLarge)
        XCTAssertEqual(ComfortAdaptations.textSize(system: .accessibility2, larger: true), .accessibility2)
        XCTAssertEqual(ComfortAdaptations.textSize(system: .medium, larger: false), .medium)
    }

    func testOnlyLightAndDarkOverrideTheDevice() {
        XCTAssertEqual(StoredAppearance.colorScheme("dark"), .dark)
        XCTAssertEqual(StoredAppearance.colorScheme("light"), .light)
        XCTAssertNil(StoredAppearance.colorScheme("system"))
        XCTAssertNil(StoredAppearance.colorScheme(""))
    }
}
