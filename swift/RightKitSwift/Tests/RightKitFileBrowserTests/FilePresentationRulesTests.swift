import XCTest
@testable import RightKitFileBrowser

final class FilePresentationRulesTests: XCTestCase {
    func testCrumbsWalkFromTheRootToTheCurrentFolder() {
        let crumbs = FilePathCrumb.trail(currentPath: "/work/app/Sources/Core", rootPath: "/work/app")
        XCTAssertEqual(crumbs.map(\.title), ["app", "Sources", "Core"])
        XCTAssertEqual(crumbs.map(\.fullPath), ["/work/app", "/work/app/Sources", "/work/app/Sources/Core"])
    }

    func testAPathOutsideTheRootGetsOneCrumb() {
        let crumbs = FilePathCrumb.trail(currentPath: "/other/place", rootPath: "/work/app")
        XCTAssertEqual(crumbs.map(\.title), ["app", "place"])
    }

    func testAliasesChooseOneGrammar() {
        XCTAssertEqual(SourceGrammar(language: " YML "), .yaml)
        XCTAssertEqual(SourceGrammar(language: "jsx"), .jsx)
        XCTAssertEqual(SourceGrammar(language: "mjs"), .javaScript)
        XCTAssertNil(SourceGrammar(language: "text"))
    }

    func testLineOffsets() {
        XCTAssertEqual(SourceLines.offset(ofLine: 1, in: "ab\ncd"), 0)
        XCTAssertEqual(SourceLines.offset(ofLine: 2, in: "ab\ncd"), 3)
        XCTAssertEqual(SourceLines.offset(ofLine: 9, in: "ab\ncd"), 5)
    }
}
