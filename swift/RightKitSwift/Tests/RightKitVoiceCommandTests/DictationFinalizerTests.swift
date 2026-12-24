import Foundation
import XCTest
@testable import RightKitVoiceCommand

@MainActor
private final class FakeServices {
    var saveSucceeds = true
    var fileExistedAtSave = false
    var endings: [DictationSurfaceEnding] = []
    var saved: [String] = []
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
            save: { raw, _, _ in
                self.saved.append(raw)
                self.fileExistedAtSave = self.fileExists
                return self.saveSucceeds
            },
            didSave: {},
            mark: { _, _ in },
            trace: { _, _ in })
    }

    func run(
        _ text: String, forcedAction: IOSVoiceCommandAction? = nil,
        ownership: (@MainActor @Sendable () -> Bool)? = nil
    ) async -> DictationStopOutcome<Int> {
        FileManager.default.createFile(atPath: url.path, contents: Data([1]))
        return await DictationFinalizer.run(
            sessionID: "s",
            parser: IOSVoiceCommandParser(wakeVariants: ["wake"]),
            cleanupURL: url,
            forcedAction: forcedAction,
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

    func testDictationThatLooksLikeACommandIsNotLost() async {
        let parser = IOSVoiceCommandParser(wakeVariants: ["wake"])
        for text in ["Shortcut for this would be to press command K", "start test"] {
            XCTAssertEqual(parser.parse(text), IOSVoiceCommandResult(transcriptText: text, action: nil))
        }
        XCTAssertEqual(parser.parse("open messages").action, .openApp(.messages))
        let named = IOSVoiceCommandParser(wakeVariants: [], additionalAliases: [.settings: ["heardright settings"]])
        XCTAssertEqual(named.parse("open Heard Right settings").action, .openApp(.settings))
        XCTAssertEqual(parser.parse("shortcut evening notes").action, .runShortcut("evening notes"))

        let launch = FakeServices()
        let launched = await launch.run("shortcut evening notes")
        XCTAssertEqual(launched, .commandOnly(action: .runShortcut("evening notes"), sessionID: "s"))
        XCTAssertEqual(launch.saved, ["shortcut evening notes"])
        XCTAssertTrue(launch.fileExistedAtSave)

        let unsaved = FakeServices()
        unsaved.saveSucceeds = false
        _ = await unsaved.run("shortcut evening notes")
        XCTAssertTrue(unsaved.fileExists)

        let app = FakeServices()
        _ = await app.run("open messages")
        XCTAssertEqual(app.saved, [])

        let forced = FakeServices()
        _ = await forced.run("open messages", forcedAction: .copyTranscript)
        XCTAssertEqual(forced.saved, ["open messages"])
        XCTAssertEqual(forced.copied, ["open messages"])
    }

    func testWordsBeforeASpokenStopAreKept() async {
        let fake = FakeServices()
        _ = await fake.run("Okay.", forcedAction: .copyTranscript)
        XCTAssertEqual(fake.saved, ["Okay."])
        XCTAssertEqual(fake.copied, ["Okay."])

        let leftover = FakeServices()
        _ = await leftover.run("stop", forcedAction: .copyTranscript)
        XCTAssertEqual(leftover.saved, [])
        XCTAssertEqual(leftover.copied, ["previous"])
    }

    func testLostOwnershipKeepsTheAudio() async {
        let fake = FakeServices()
        let outcome = await fake.run("hello", ownership: { false })
        XCTAssertEqual(outcome, .cancelled(sessionID: "s"))
        XCTAssertTrue(fake.fileExists)
    }
}
