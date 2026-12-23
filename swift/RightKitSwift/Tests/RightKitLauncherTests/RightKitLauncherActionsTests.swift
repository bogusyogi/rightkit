#if os(macOS)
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
