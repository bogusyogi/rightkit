import Foundation
import XCTest
@testable import RightKitVoiceCommand

@MainActor
private final class FakeServices {
    var saveSucceeds = true
    var fileExistedAtSave = false
    var endings: [DictationSurfaceEnding] = []
    var copied: [String] = []
    let url = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)

    var fileExists: Bool { FileManager.default.fileExists(atPath: url.path) }

    var services: DictationFinalizeServices<Int> {
        DictationFinalizeServices(
            takeDecodeTelemetry: { DictationDecodeTelemetry() },
            trimOnsetResidue: { _ in nil },
            endSurface: { self.endings.append($0) },
            latestTranscript: { "previous" },
            copy: { self.copied.append($0); return true },
            polish: { ($0, "none") },
            save: { _, _, _ in
                self.fileExistedAtSave = self.fileExists
                return self.saveSucceeds
            },
            didSave: {},
            mark: { _, _ in },
            trace: { _, _ in })
    }

    func run(_ text: String, ownership: (@MainActor @Sendable () -> Bool)? = nil) async -> DictationStopOutcome<Int> {
        FileManager.default.createFile(atPath: url.path, contents: Data([1]))
        return await DictationFinalizer.run(
            sessionID: "s",
            parser: IOSVoiceCommandParser(wakeVariants: ["wake"]),
            cleanupURL: url,
            ownership: ownership,
            services: services
        ) {
            DictationDecode(text: text, engine: 1, engineName: "e", engineTagName: "t")
        }
    }
}

@MainActor
final class DictationFinalizerTests: XCTestCase {
    func testAudioIsRemovedOnlyAfterTheTranscriptIsSaved() async {
        let fake = FakeServices()
        let outcome = await fake.run("hello there")
        XCTAssertEqual(outcome, .copied(text: "hello there", sessionID: "s", engine: 1, action: nil))
        XCTAssertTrue(fake.fileExistedAtSave)
        XCTAssertFalse(fake.fileExists)
    }

    func testFailedSaveKeepsTheAudio() async {
        let fake = FakeServices()
        fake.saveSucceeds = false
        let outcome = await fake.run("hello there")
        XCTAssertEqual(outcome, .failed(status: "Transcript could not be saved.", sessionID: "s", audioURL: fake.url))
        XCTAssertTrue(fake.fileExists)
        XCTAssertTrue(fake.copied.isEmpty)
    }

    func testNoWordsKeepsTheAudio() async {
        let fake = FakeServices()
        let outcome = await fake.run("   ")
        XCTAssertEqual(outcome, .empty(sessionID: "s", audioURL: fake.url))
        XCTAssertTrue(fake.fileExists)
    }

    func testLostOwnershipKeepsTheAudio() async {
        let fake = FakeServices()
        let outcome = await fake.run("hello", ownership: { false })
        XCTAssertEqual(outcome, .cancelled(sessionID: "s"))
        XCTAssertTrue(fake.fileExists)
    }
}
