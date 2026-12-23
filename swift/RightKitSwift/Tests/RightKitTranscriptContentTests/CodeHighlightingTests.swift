import XCTest

@testable import RightKitTranscriptContent

final class CodeHighlightingTests: XCTestCase {
    func testJSONKeysArePaintedOverStrings() {
        let code = "{\"a\": 1}"
        let spans = CodeHighlighting.spans(in: code, language: "json")
        XCTAssertEqual(spans.last.map { String(code[$0.range]) }, "\"a\"")
        XCTAssertEqual(spans.last?.token, .keyword)
    }

    func testRenderCacheDropsTheOldestEntry() {
        let cache = RenderCache<Int>(maxEntries: 32)
        for index in 0...32 { cache.insert(index, for: "\(index)") }
        XCTAssertNil(cache.value(for: "0"))
        XCTAssertEqual(cache.value(for: "32"), 32)
    }

    func testSemanticExtractorCollectsShellCommandsAndLinks() {
        let snapshot = MessageSemanticExtractor.live.extract(from: "see https://example.com\n```sh\nls\n```")
        XCTAssertEqual(snapshot.commandHints, ["ls"])
        XCTAssertEqual(snapshot.links, ["https://example.com"])
        XCTAssertTrue(snapshot.hasCodeBlock)
    }
}
