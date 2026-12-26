#if os(macOS)
import XCTest
@testable import RightKitWindowControl

final class FullScreenWatcherTests: XCTestCase {
    @MainActor
    func testFinderIsIgnoredForTheVisibleFrameUnlessTold() {
        let watcher = RightKitFullScreenWatcher(screen: { nil }, onCheck: {})
        XCTAssertEqual(watcher.visibleFrameIgnoring, ["com.apple.finder"])
    }
}
#endif
