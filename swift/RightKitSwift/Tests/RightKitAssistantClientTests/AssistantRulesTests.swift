import XCTest
@testable import RightKitAssistantClient
import RightKitPresentation

final class AssistantRulesTests: XCTestCase {
    func testEachRefusalCodeHasItsCaseAndOthersKeepTheComputersWords() {
        let codes: [(String, AssistantRefusal)] = [
            ("agent_off", .questionsOff), ("ask_queue_full", .askQueueFull), ("assistant_google_off", .inboxOff),
            ("remote_off", .inboxOff), ("forbidden", .notYours), ("phone_off", .phonesOff),
            ("agent_actions_off", .actingOff), ("denied", .approvalsOff), ("unknown_device", .unknownDevice),
            ("key_not_enrolled", .keyNotEnrolled),
        ]
        for (code, refusal) in codes {
            XCTAssertEqual(AssistantRefusal(code: code), refusal, code)
        }
        XCTAssertNil(AssistantRefusal(code: "ask_failed"))
    }

    func testTheOutcomeOfAProfileAnswer() {
        XCTAssertEqual(ProfileAnswerOutcome(word: "reconfirmed"), .reconfirmed)
        XCTAssertEqual(ProfileAnswerOutcome(word: "changed"), .changed)
        XCTAssertEqual(ProfileAnswerOutcome(word: "created"), .saved)
    }

    func testAProfileAnswerNeedsWordsAndNoSaveRunning() {
        XCTAssertTrue(ProfileAnswerRules.canAnswer(" London ", saving: false))
        XCTAssertFalse(ProfileAnswerRules.canAnswer(" \n ", saving: false))
        XCTAssertFalse(ProfileAnswerRules.canAnswer("London", saving: true))
        XCTAssertEqual(ProfileAnswerRules.typed(" London \n"), "London")
        XCTAssertEqual(ProfileAnswerRules.shown(String(repeating: "a", count: 201)).count, 200)
    }

    func testOnlyAStaleReasonIsAReview() {
        func question(_ reason: String) -> ProfileThreadQuestion {
            ProfileThreadQuestion(area: "a", key: "k", prompt: nil, reason: reason, current: nil)
        }
        XCTAssertTrue(question("stale").isReview)
        XCTAssertFalse(question("missing").isReview)
    }

    func testTheMisfirePolicyOfASchedule() {
        func policy(_ word: String) -> ScheduleMisfire? {
            PhoneSchedule(id: "s", label: "l", misfire: word, runs: [], engineDigest: "e").misfirePolicy
        }
        XCTAssertEqual(policy("skip"), .skip)
        XCTAssertEqual(policy("coalesce"), .coalesce)
        XCTAssertEqual(policy("catch_up"), .catchUp)
        XCTAssertNil(policy(""))
    }

    func testTheFingerprintOfAHeldMessageIsTheStartOfItsBinding() {
        func fingerprint(_ bind: String) -> String {
            HeldApproval(id: "h", kind: "k", scope: "s", origin: "o", bind: bind, summary: "m", created: .now).fingerprint
        }
        XCTAssertEqual(fingerprint("0123456789abcdef"), "01234567")
        XCTAssertEqual(fingerprint("012"), "012")
    }
}
