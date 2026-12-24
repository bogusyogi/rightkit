#if os(macOS)
import XCTest
@testable import RightKitLauncher

final class RightKitTypedSnippetTests: XCTestCase {
    func testATypedSnippetIsFilledWithAnEmptyArgument() {
        let snippets = [RightKitLauncherSnippet(name: "n", keyword: ";n", body: "{date} {clipboard}.")]
        XCTAssertEqual(
            RightKitLauncherTemplate.typed(forKeyword: ";n", in: snippets, clipboard: "c", date: "d"), "d c.")
        XCTAssertNil(RightKitLauncherTemplate.typed(forKeyword: ";x", in: snippets, clipboard: "c", date: "d"))
    }
}
#endif
