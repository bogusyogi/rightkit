import XCTest
@testable import RightKitLauncher

final class RightKitSnippetInPlaceTests: XCTestCase {
    func testOnlyBodiesWithoutAnArgumentExpandInPlace() {
        let snippets = [
            RightKitLauncherSnippet(name: "Sign", keyword: ";s", body: "Regards"),
            RightKitLauncherSnippet(name: "Empty", keyword: ";e", body: ""),
            RightKitLauncherSnippet(name: "Ask", keyword: ";a", body: "Hi {argument}"),
        ]
        XCTAssertEqual(RightKitSnippetNesting.inPlaceKeywords(in: snippets), [";s"])
        XCTAssertEqual(RightKitSnippetNesting.inPlaceBody(forKeyword: ";s", in: snippets), "Regards")
        XCTAssertNil(RightKitSnippetNesting.inPlaceBody(forKeyword: ";a", in: snippets))
        XCTAssertNil(RightKitSnippetNesting.inPlaceBody(forKeyword: ";e", in: snippets))
    }
}
