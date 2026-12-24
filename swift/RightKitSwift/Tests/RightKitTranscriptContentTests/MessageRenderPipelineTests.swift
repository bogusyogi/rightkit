import RightKitTranscriptContent
import XCTest

final class MessageRenderPipelineTests: XCTestCase {
    private final class Parsed: Sendable {
        let text: String
        init(_ text: String) { self.text = text }
    }

    func testParserReceivesTextWithItsLinksNormalized() {
        let pipeline = MessageRenderPipeline(linkNormalizer: MessageLinkNormalizer(fileScheme: "host")) { $0 }
        XCTAssertTrue(pipeline.render("see src/main.swift").hasPrefix("see [src/main.swift](host://open?ref="))
    }

    func testTheSameMessageIsParsedOnce() {
        let pipeline = MessageRenderPipeline { Parsed($0) }
        let first = pipeline.render("one")
        XCTAssertTrue(pipeline.render("one") === first)
        XCTAssertEqual(pipeline.render("two").text, "two")
    }
}
