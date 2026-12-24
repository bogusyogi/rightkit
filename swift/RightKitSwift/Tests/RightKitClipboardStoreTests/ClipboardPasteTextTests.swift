#if os(macOS)
import AppKit
import RightKitAppleCredentials
import XCTest

@testable import RightKitClipboardStore

/// Text the host pastes is its own write: it is on the pasteboard before the keystroke and never enters history.
@MainActor
final class ClipboardPasteTextTests: XCTestCase {
    func testPastedTextIsOnThePasteboardFirstAndIsNotKept() async throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent("clip-paste-" + UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let pasteboard = NSPasteboard.general
        let before = pasteboard.string(forType: .string)
        defer {
            try? FileManager.default.removeItem(at: folder)
            pasteboard.clearContents()
            if let before { pasteboard.setString(before, forType: .string) }
        }

        let seal = ClipSeal(
            ClipSealConfiguration(magic: Data("TEST1".utf8), service: "test.clips.paste", account: "history-key",
                                  logSubsystem: "test", logCategory: "clips"),
            store: AppleCredentialStore(service: "test.clips.paste", backend: InMemoryAppleCredentialBackend()))
        let engine = ClipHistoryEngine(configuration: ClipEngineConfiguration(
            directory: { folder }, disk: ClipDisk(seal: seal, defaultBoardColour: "#000000"),
            queueLabel: "clip-paste-tests", writer: "tests",
            ownType: NSPasteboard.PasteboardType("com.example.own-write"),
            sourceType: NSPasteboard.PasteboardType("com.example.source"),
            sourceApp: ClipSourceApp(id: "com.example.app", name: "App"), boardPalette: [], neutralColour: "#000000"), burst: { nil })
        var settings = ClipEngineSettings()
        settings.enabled = true
        settings.encrypt = false
        settings.excludedApps = []
        engine.engineSettings = settings
        defer {
            settings.enabled = false
            engine.engineSettings = settings
        }

        func wait(until done: () -> Bool) async throws {
            for _ in 0..<100 where !done() { try await Task.sleep(nanoseconds: 50_000_000) }
        }

        try await wait { engine.isLoaded }
        pasteboard.clearContents()
        pasteboard.setString("copied elsewhere", forType: .string)
        try await wait { engine.count == 1 }
        XCTAssertEqual(engine.count, 1, "the watcher is capturing")

        var onPasteboardAtSend: String?
        engine.paste(text: "typed by the host") { onPasteboardAtSend = pasteboard.string(forType: .string) }
        XCTAssertEqual(onPasteboardAtSend, "typed by the host")

        try await Task.sleep(nanoseconds: 2_500_000_000)
        XCTAssertEqual(engine.count, 1)
    }
}
#endif
