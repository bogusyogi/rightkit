#if os(macOS)
import XCTest
@testable import RightKitFinderMenu

final class FinderMenuEntriesTests: XCTestCase {
    func testCutIsOfferedOnItemsOnlyAndHiddenEntriesAreLeftOut() {
        XCTAssertEqual(RightKitFinderMenuEntries.offered(onItems: true, hidden: []),
                       [.cut, .copyPath, .openTerminal])
        XCTAssertEqual(RightKitFinderMenuEntries.offered(onItems: false, hidden: []),
                       [.copyPath, .openTerminal])
        XCTAssertEqual(RightKitFinderMenuEntries.offered(onItems: true, hidden: [.copyPath]),
                       [.cut, .openTerminal])
        XCTAssertEqual(RightKitFinderMenuEntries.offered(onItems: false, hidden: [.copyPath, .openTerminal]), [])
    }
}
#endif
