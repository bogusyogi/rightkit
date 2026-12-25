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

    /// Drives `FrontWatch` as `.task(id:)` does: a changed value runs it again.
    @MainActor
    func testAScreenWatchesOnlyInFrontAndUnlocked() async {
        let scenes: [(ScenePhase, locked: Bool)] = [
            (.inactive, false), (.background, false),
            (.active, false), (.active, false),
            (.inactive, false), (.active, false),
            (.active, true), (.background, true), (.active, true),
            (.active, false),
        ]
        var starts = 0
        var seen: [Int] = []
        var last: FrontWatch?
        for (phase, locked) in scenes {
            let next = FrontWatch(inFront: phase.isInFront, locked: locked)
            if next != last { await next.run { starts += 1 } }
            last = next
            seen.append(starts)
        }
        XCTAssertEqual(seen, [0, 0, 1, 1, 1, 2, 2, 2, 2, 3])
    }

    func testWhatEachChangeOpensAgain() {
        let changes = TappedNotificationChange.allCases
        XCTAssertEqual(changes.filter(\.opensChat), [.chatTapped, .listRead])
        XCTAssertEqual(changes.filter(\.opensRoute), [.pushTapped, .lockChanged, .listRead])
    }
}
#endif
