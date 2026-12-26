#if os(macOS)
import XCTest
import RightKitHotkeys

@MainActor
final class MainHotkeyLifecycleTests: XCTestCase {
    private final class Host: RightKitMainHotkeyLifecycleHost {
        var calls: [String] = []
        var refusal: String?
        var others: [String] = []

        func releaseMainKey() { calls.append("release") }
        func startKeyTap(_ key: String) -> Bool { calls.append("tap"); return true }
        func stopKeyTap() { calls.append("stopTap") }
        func registerKey(_ key: String) -> String? { calls.append("register"); return refusal }
        func holders(of key: String) -> [RightKitHotkeyHolder] { [] }
        func askWhoKeeps(_ key: String, holders: [RightKitHotkeyHolder], refused: Bool) { calls.append("ask") }
        func yieldedLine(_ key: String, holders: [RightKitHotkeyHolder]) -> String { "" }
        func registeredAfterTapFailed(_ key: String) {}
        func releaseOtherKeys() { calls.append("releaseOthers") }
        func bindOtherKeys() -> [String] { calls.append("bindOthers"); return others }
        func forgetConflictAnswer() { calls.append("forget") }
        func mainKeyTurnedOn() { calls.append("on") }
        func mainKeyTurnedOff() { calls.append("off") }
    }

    private let answers = RightKitHotkeyConflictAnswers(takeOver: "mine", yield: "theirs")

    func testAnUnchangedKeyIsNotBoundAgainAndItsProblemStays() {
        let lifecycle = RightKitMainHotkeyLifecycle<String>(answers: answers)
        let host = Host()
        host.refusal = "taken"
        host.others = ["other"]
        lifecycle.apply(enabled: true, key: "a", conflict: "", host: host)
        XCTAssertEqual(host.calls, ["releaseOthers", "on", "stopTap", "register", "ask", "bindOthers"])
        XCTAssertEqual(lifecycle.problem, "taken other")
        host.calls = []
        host.others = []
        lifecycle.apply(enabled: true, key: "a", conflict: "", host: host)
        XCTAssertEqual(host.calls, ["releaseOthers", "on", "bindOthers"])
        XCTAssertEqual(lifecycle.problem, "taken")
        host.calls = []
        lifecycle.apply(enabled: false, key: "a", conflict: "", host: host)
        XCTAssertEqual(host.calls, ["releaseOthers", "release", "stopTap", "off"])
        XCTAssertNil(lifecycle.problem)
    }

    func testAnAnswerMovesTheKeyBeforeItIsKept() {
        var steps: [String] = []
        typealias Answer = RightKitHotkeyConflictQuestion<String>.Answer
        answers.apply(Answer.yield(offer: "b"), move: { steps.append("move \($0)") },
                      store: { steps.append("store \($0)") }, chooseAnother: { steps.append("choose") })
        answers.apply(Answer.chooseAnother, move: { steps.append("move \($0)") },
                      store: { steps.append("store \($0)") }, chooseAnother: { steps.append("choose") })
        XCTAssertEqual(steps, ["move b", "store theirs", "store theirs", "choose"])
        XCTAssertTrue(answers.isStillOpen("a", current: "a", enabled: true, stored: ""))
        XCTAssertFalse(answers.isStillOpen("a", current: "b", enabled: true, stored: ""))
        XCTAssertFalse(answers.isStillOpen("a", current: "a", enabled: true, stored: "mine"))
    }
}
#endif
