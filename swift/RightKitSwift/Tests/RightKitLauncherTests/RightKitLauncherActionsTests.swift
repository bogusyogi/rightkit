#if os(macOS)
import AppKit
import XCTest
@testable import RightKitSystem
@testable import RightKitLauncher

final class RightKitLauncherActionsTests: XCTestCase {
    func testTemplateFillsKnownNamesAndKeepsTheRest() {
        XCTAssertEqual(RightKitLauncherTemplate.fill("a {x} {y} {z", ["x": "1"]), "a 1 {y} {z")
    }

    func testURLTextEncodesReservedCharacters() {
        XCTAssertEqual(RightKitURLText.encode("a b&c"), "a%20b%26c")
        XCTAssertEqual(RightKitWebEngine.google.url(for: "a b")?.absoluteString,
                       "https://www.google.com/search?q=a%20b")
        XCTAssertEqual(RightKitChatGPTHandoff.webLink(for: "a b")?.absoluteString,
                       "https://chatgpt.com/?q=a%20b")
    }

    func testAQuicklinkEncodesEveryValueForAURLAndNoneForAPath() {
        let values = ["query": "a b", "clipboard": "x&y=#z"]
        XCTAssertEqual(RightKitLauncherTemplate.fillTarget("https://h/?q={query}&c={clipboard}", values),
                       "https://h/?q=a%20b&c=x%26y%3D%23z")
        XCTAssertEqual(RightKitLauncherTemplate.fillTarget("~/Notes/{query}/{clipboard}", values),
                       "~/Notes/a b/x&y=#z")
        XCTAssertEqual(RightKitLauncherTemplate.fillTarget("{clipboard}", ["clipboard": "https://h/a"]),
                       "https://h/a")
    }

    @MainActor
    func testAConcealedOrTransientPasteboardIsNotRead() {
        let board = NSPasteboard.withUniqueName()
        defer { board.releaseGlobally() }
        board.clearContents()
        board.setString("plain", forType: .string)
        XCTAssertEqual(RightKitLauncherTemplate.text(on: board), "plain")
        for marker in ["org.nspasteboard.ConcealedType", "org.nspasteboard.TransientType"] {
            board.clearContents()
            board.setString("secret", forType: .string)
            board.setString("", forType: .init(marker))
            XCTAssertEqual(RightKitLauncherTemplate.text(on: board), "")
        }
    }

    func testShellReportJoinsStreamsAndStatus() {
        let words = RightKitShellCommand.Words(
            couldNotStart: { "no: \($0)" }, exited: { "exit \($0)" }, noOutput: "none")
        let failed = RightKitProcessResult(
            stdout: "out\n", stderr: "err\n", status: 2, timedOut: false, launchError: nil)
        XCTAssertEqual(RightKitShellCommand.report(failed, words: words), "out\n\nerr\n\nexit 2")
        let quiet = RightKitProcessResult(
            stdout: "", stderr: "", status: 0, timedOut: false, launchError: nil)
        XCTAssertEqual(RightKitShellCommand.report(quiet, words: words), "none")
    }
}
#endif
