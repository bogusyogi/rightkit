import XCTest

@testable import RightKitAgentClient

final class TranscriptExporterTests: XCTestCase {
    func testHostNamesAppearInTheExport() {
        let exporter = TranscriptExporter(identity: TranscriptExportIdentity(
            heading: "H", assistantName: "Bot", schema: "s.v1", filenamePrefix: "p"
        ))
        let messages = [TranscriptMessage(id: "a1", role: .assistant, text: "hi")]
        XCTAssertEqual(exporter.markdown(for: messages), "# H\n\n## Bot\n\nhi\n")
        XCTAssertEqual(exporter.filename(sessionId: "abcdefghij", title: "My chat", format: .json), "p-My-chat-abcdefgh.json")
        XCTAssertEqual(exporter.jsonDocument(for: messages).schemaVersion, "s.v1")
    }
}
