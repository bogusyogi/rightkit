import RightKitUpdate
import XCTest

final class ReleaseNotesTextTests: XCTestCase {
    func testTagsGoAndEntitiesAreDecodedOnce() {
        XCTAssertEqual(ReleaseNotesText.plain("<p>Fast &amp; small</p>\n<ul><li>Set&nbsp;it</li></ul>"),
                       "Fast & small Set it")
        XCTAssertEqual(ReleaseNotesText.plain("&amp;lt;key&amp;gt; It&#8217;s &#39;on&#39;"),
                       "&lt;key&gt; It\u{2019}s 'on'")
    }
}
