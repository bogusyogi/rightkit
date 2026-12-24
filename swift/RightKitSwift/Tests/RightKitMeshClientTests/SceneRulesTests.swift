#if canImport(SwiftUI)
import SwiftUI
import XCTest
@testable import RightKitMeshClient

final class SceneRulesTests: XCTestCase {
    func testOnlyAnAppInFrontReadsAnotherScreen() {
        XCTAssertTrue(ScenePhase.active.isInFront)
        XCTAssertFalse(ScenePhase.inactive.isInFront)
        XCTAssertFalse(ScenePhase.background.isInFront)
    }

    func testWhatEachChangeOpensAgain() {
        let changes = TappedNotificationChange.allCases
        XCTAssertEqual(changes.filter(\.opensChat), [.chatTapped, .listRead])
        XCTAssertEqual(changes.filter(\.opensRoute), [.pushTapped, .lockChanged, .listRead])
    }
}
#endif
