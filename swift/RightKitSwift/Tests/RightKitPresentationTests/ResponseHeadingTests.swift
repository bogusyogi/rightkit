import XCTest
@testable import RightKitPresentation

final class ResponseHeadingTests: XCTestCase {
    private func document(_ elements: [TextElement]) -> ResponseDocument {
        ResponseDocument(id: "d", revision: 1, canonicalText: "", blocks: [
            ResponseBlock(id: "b", fallbackText: "",
                          content: .text(TextDocument(elements: elements, unformatted: false))),
        ])
    }

    func testAHeadingIsFoundInAnyTextBlock() {
        XCTAssertTrue(document([.lineBreak, .heading(level: 2, inline: [InlineRun("a")])]).hasHeading)
        XCTAssertFalse(document([.paragraph([InlineRun("a")])]).hasHeading)
    }
}
