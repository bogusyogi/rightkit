import XCTest
@testable import RightKitTranscriptContent

private struct Input: RightKitTranscriptExportInput {
    let transcriptExportSessionID = "s1"
    let transcriptExportTitle: String
    let transcriptExportMessages: [RightKitTranscriptExportMessage]
}

final class TranscriptContentTests: XCTestCase {
    func testMarkdownUsesNeutralWords() {
        let input = Input(transcriptExportTitle: " ", transcriptExportMessages: [
            RightKitTranscriptExportMessage(id: "1", role: .user, kind: .text, text: "hi"),
            RightKitTranscriptExportMessage(id: "2", role: .bot, kind: .screen),
        ])
        XCTAssertEqual(
            RightKitTranscriptExportFormatter.markdown(from: input),
            "# conversation\n\n**User:**\n\nhi\n\n> [screen capture]\n")
    }

    func testPackageNewerSchemaIsRefused() {
        XCTAssertThrowsError(try RightKitSessionPackageImporter.decode(Data(#"{"schema_version":2}"#.utf8))) {
            XCTAssertEqual(
                $0 as? RightKitSessionPackageImportError,
                .unsupportedSchemaVersion(found: 2, maxSupported: 1))
        }
    }

    func testSanitizerStripsColourSequences() {
        XCTAssertEqual(TerminalOutputSanitizer.strip("\u{1B}[31mred\u{1B}[0m"), "red")
    }

    func testFileLinkUsesGivenScheme() {
        let normalized = MessageLinkNormalizer(fileScheme: "host").normalize("see src/main.swift")
        XCTAssertTrue(normalized.hasPrefix("see [src/main.swift](host://open?ref="))
    }

    func testLinksInsideCodeStayUntouched() {
        let normalizer = MessageLinkNormalizer(fileScheme: "host")
        for code in [
            "run `curl https://example.com/x` now",
            "run `cat src/main.swift` now",
            "``a `src/main.swift` b``",
            "~~~\nsee src/main.swift\n~~~",
            "```sh\ncurl https://example.com/x",
            "````\n```\n`src/main.swift`\n````",
        ] {
            XCTAssertEqual(normalizer.normalize(code), code)
        }
        XCTAssertTrue(normalizer.normalize("```\nx\n```\nsee `src/main.swift`").contains("[src/main.swift](host://"))
    }

    func testDisplayStripsBeforeItCuts() {
        XCTAssertEqual(TerminalOutputSanitizer.display("\u{1B}[31mred\u{1B}[0m", limit: 2), "re")
    }
}
