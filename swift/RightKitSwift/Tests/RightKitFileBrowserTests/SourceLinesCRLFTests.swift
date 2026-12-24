import XCTest

@testable import RightKitFileBrowser

final class SourceLinesCRLFTests: XCTestCase {
    func testCRLFTextSplitsIntoLinesAndJoinsBackToTheSameBytes() {
        let lines = SourceLines.lines("a\r\nb\r\nc")
        XCTAssertEqual(lines.count, 3)
        XCTAssertEqual(lines.joined(separator: "\n"), "a\r\nb\r\nc")
    }

    func testJumpToALineInACRLFFileLandsOnThatLine() {
        XCTAssertEqual(SourceLines.offset(ofLine: 2, in: "a\r\nb"), 2)
    }

    func testDiffOfACRLFFileChangesOnlyTheChangedLine() {
        XCTAssertEqual(makeSimpleDiff(oldText: "a\r\nb", newText: "a\r\nc"), "  a\r\n- b\n+ c")
    }
}
