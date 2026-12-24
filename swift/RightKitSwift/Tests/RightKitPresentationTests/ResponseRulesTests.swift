import XCTest
@testable import RightKitPresentation

final class ResponseRulesTests: XCTestCase {
    func testTones() {
        XCTAssertEqual(DisplayTone(status: "Offline, was direct"), .idle)
        XCTAssertEqual(DisplayTone(status: "Refused, online"), .problem)
        XCTAssertEqual(DisplayTone(status: "Nearby"), .ok)
        XCTAssertEqual(DisplayTone(status: "Via relay"), .info)
        XCTAssertEqual(DisplayTone(status: "Connecting"), .warning)
        XCTAssertEqual(DisplayTone(receipt: "Held"), .warning)
        XCTAssertEqual(DisplayTone(receipt: "else"), .idle)
        XCTAssertEqual(DisplayTone(receipt: "Delivered"), .ok)
        XCTAssertEqual(DisplayTone(receipt: "sent"), .info)
        XCTAssertEqual(DisplayTone(receipt: "unsupported"), .problem)
    }

    func testLinkShowsItsAddress() {
        let link = URL(string: "https://example.com/x")!
        let runs = [
            InlineRun("Bank", emphasis: false, strong: false, code: false, link: link),
            InlineRun(link.absoluteString, emphasis: false, strong: false, code: false, link: link),
        ]
        let text = String(runs.attributed { _ in }.characters)
        XCTAssertEqual(text, "Bank (https://example.com/x)https://example.com/x")
    }

    func testTableFillsMissingHeadersAndCells() {
        let table = DisplayTable(headers: ["A", ""], rows: [["1", "2", "3"], []])
        XCTAssertEqual((0..<3).map { table.header($0) { "Column \($0)" } }, ["A", "Column 2", "Column 3"])
        XCTAssertEqual(table.columns(of: table.rows[0]), 3)
        XCTAssertEqual(table.cell(1, of: table.rows[1]), "")
    }

    func testShortOpeningParagraphLeads() {
        let short = TextElement.paragraph([InlineRun("Yes.")])
        XCTAssertTrue(TextDocument(elements: [short, short], unformatted: false).leadsWithParagraph(maximumCharacters: 4))
        XCTAssertFalse(TextDocument(elements: [short, short], unformatted: false).leadsWithParagraph(maximumCharacters: 3))
        XCTAssertFalse(TextDocument(elements: [short], unformatted: false).leadsWithParagraph(maximumCharacters: 4))
        let broken = TextElement.paragraph([InlineRun("a\nb")])
        XCTAssertFalse(TextDocument(elements: [broken, short], unformatted: false).leadsWithParagraph(maximumCharacters: 4))
    }
}
