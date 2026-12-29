#if os(macOS)
import RightKitEngineClient
import XCTest
@testable import RightKitLauncher

@MainActor
final class RightKitLauncherSessionTests: XCTestCase {
    enum Section: Int, RightKitLauncherSections {
        case answer, open, pinned, apps, running, quicklinks, snippets, commands
        case shortcuts, clipboard, dictionary, files, notes, assistant, web
    }

    struct Words: RightKitLauncherWords {
        let clipboardPrefixes = ["clip"], notesPrefixes = ["notes"], askPrefixes = ["ask"]
        let trashWord = "trash", definePrefix = "define ", quitAllPhrase = "quit all"
        let questionOpeners: Set<String> = ["what"]
        let notesCommand = (names: ["Notes"], types: "notes"), askCommand = (names: ["Ask"], types: "ask ")
        let commandRunning = "running"
        let shell = RightKitShellCommand.Words(couldNotStart: { $0 }, exited: { "\($0)" }, noOutput: "none")
        let appSymbol = "app", conversionSymbol = "swap"
        let quitAll = RightKitLauncherText("quit", nil, ""), noDeletedNotes = RightKitLauncherText("none", nil, "")
        let deletedNotes = RightKitLauncherText("deleted", nil, ""), notesCommandRow = RightKitLauncherText("notes", nil, "")
        func text(_ title: String) -> RightKitLauncherText { RightKitLauncherText(title, nil, "") }
        func appSubtitle(_ place: RightKitLauncherAppPlace, pinned: Bool, running: Bool) -> String? { nil }
        func answer(_ answer: String, to question: String) -> RightKitLauncherText { text(answer) }
        func openURL(_ typed: String) -> RightKitLauncherText { text(typed) }
        func openPath(_ name: String, path: String, isDirectory: Bool) -> RightKitLauncherText { text(name) }
        func quicklink(_ name: String, argument: String, target: String) -> RightKitLauncherText { text("\(name) \(target)") }
        func snippet(_ name: String, firstLine: String) -> RightKitLauncherText { text("\(name) \(firstLine)") }
        func note(_ note: RightKitNote, trashed: Bool) -> RightKitLauncherText { text(note.title) }
        func newNote(_ typed: String) -> RightKitLauncherText { text("new") }
        func askHint(_ ask: RightKitLauncherAsk) -> RightKitLauncherText { text("hint") }
        func askHere(_ question: String) -> RightKitLauncherText { text(question) }
        func handoff(_ question: String, hasApp: Bool) -> RightKitLauncherText { text(question) }
        func chat(_ entry: RightKitLauncherChatEntry) -> RightKitLauncherText { text(entry.question) }
        func webSearch(_ typed: String, engine: RightKitWebEngine) -> RightKitLauncherText { text(typed) }
        func command(_ name: String) -> RightKitLauncherText { text(name) }
        func askCommandRow(_ ask: RightKitLauncherAsk) -> RightKitLauncherText { text("ask") }
        func shortcut(_ name: String, alias: String?) -> RightKitLauncherText { text(name) }
        func definition(_ word: String, found: String?) -> RightKitLauncherText { text(word) }
        func file(_ name: String, folder: String, isDirectory: Bool) -> RightKitLauncherText { text(name) }
        func searchCut(_ cut: RightKitFileSearch.Cut) -> RightKitLauncherText { text("cut") }
    }

    private func session(_ ask: RightKitLauncherAsk = .here) -> RightKitLauncherSession<Section> {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        addTeardownBlock { try? FileManager.default.removeItem(at: folder) }
        let session = RightKitLauncherSession<Section>(words: Words(), services: RightKitLauncherServices(
            index: RightKitAppIndex(roots: []), usage: RightKitLauncherUsage(fileURL: folder.appendingPathComponent("usage")),
            rates: RightKitCurrencyRateStore(
                cacheURL: folder.appendingPathComponent("rates"),
                endpoints: .init(fiat: "", coins: { $0 }, coinIDs: [:]), record: { _, _ in }),
            notes: RightKitNotes(folder: { folder.appendingPathComponent("Notes") }),
            files: RightKitFileSearch(engine: { _, _, _ in nil }), icons: RightKitIconCache(queueLabel: "test"),
            answers: RightKitLauncherAnswerSession(
                store: RightKitLauncherChatStore(fileURL: folder.appendingPathComponent("chat")),
                request: { _ in EngineAnswer(answer: "", provider: nil) }, failureText: { "\($0)" }),
            meter: RightKitLauncherMeter(now: { 1 }, began: { {} }, record: { _, _ in })))
        session.options = RightKitLauncherOptions(currency: false, dictionary: false, shortcuts: false, calculator: true,
                                                  ask: ask, webEngine: .bing)
        return session
    }

    func testAQuestionPutsTheAskRowFirst() {
        let here = session()
        here.query = "what is a cat"
        XCTAssertEqual(here.items.map(\.id), ["ai-ask", "web-search"])
        let handoff = session(.handoff)
        handoff.query = "zzqx"
        XCTAssertEqual(handoff.items.map(\.id), ["web-ask-chatgpt", "web-search"])
    }

    func testACalculationComesFirst() {
        let session = session(.off)
        session.query = "2+3"
        XCTAssertEqual(session.items.first?.title, "5")
        XCTAssertEqual(session.items.last?.id, "web-search")
    }

    func testAnEntryIsReachedByItsKeyword() {
        let session = session(.off)
        session.config.quicklinks = [.init(name: "Maps", keyword: "m", template: ""),
                                     .init(name: "", keyword: "m", template: "https://x/{query}")]
        session.query = "m a b"
        XCTAssertEqual(session.items.first?.id, "quicklink:1")
        XCTAssertEqual(session.items.first?.title, "m https://x/a%20b")
    }

    func testAWordForTheLotFindsEveryNamedItem() {
        let one = RightKitLauncherQuery.named("back", in: ["Backup", "Media"], name: { $0 }, allOn: ["disk"])
        XCTAssertEqual(one.items, ["Backup"])
        XCTAssertFalse(one.isAll)
        XCTAssertEqual(RightKitLauncherQuery.named("disk", in: ["Backup", "Media"], name: { $0 }, allOn: ["disk"]).items.count, 2)
    }

    func testTheNamesSentWithAQueryHoldNoClipboardText() {
        let rows = [
            RightKitLauncherItem<Section>(id: "app", section: .apps, .init("Safari", nil, "")) {},
            RightKitLauncherItem<Section>(id: "clip:a", section: .clipboard, .init("hunter2", nil, "")) {},
            RightKitLauncherItem<Section>(id: "clip:b", section: .notes, .init("hunter3", nil, ""), clipID: "b") {},
            RightKitLauncherItem<Section>(id: "word", section: .dictionary, .init("a definition", nil, "")) {},
            RightKitLauncherItem<Section>(id: "ask", section: .assistant, .init("Ask", nil, "")) {},
        ]
        XCTAssertEqual(RightKitLauncherRelatedTexts.names(of: rows), ["Safari"])
    }

    func testAConfirmationStaysUntilItRunsOrTheTextChanges() {
        let session = session()
        var ran = 0
        let row = { @MainActor in
            RightKitLauncherItem<Section>(id: "sure", section: .clipboard, .init("sure", nil, "")) { ran += 1 }
        }
        session.confirm(row)
        XCTAssertEqual(session.items.map(\.id), ["sure"])
        session.activate()
        XCTAssertEqual(ran, 1)
        XCTAssertFalse(session.isConfirmingClear)
        session.confirm(row)
        session.query = "z"
        XCTAssertFalse(session.isConfirmingClear)
    }
}
#endif
