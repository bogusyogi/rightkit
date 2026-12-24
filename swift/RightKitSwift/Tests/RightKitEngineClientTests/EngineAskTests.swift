import Foundation
import XCTest

@testable import RightKitEngineClient

final class EngineAskTests: XCTestCase {
    private let words = EngineAskWords(notRunning: "off", unanswered: { "failed: \($0)" })

    func testTheEnginesMessageIsKeptUnlessItIsNotRunning() {
        func message(_ code: String) -> String {
            EngineAsk.failure(for: EngineError(code: code, message: "m", retryable: false), words: words).message
        }
        XCTAssertEqual(message("no_provider"), "m")
        XCTAssertEqual(message("busy"), "m")
        XCTAssertEqual(message("engine_off"), "off")
        XCTAssertEqual(message("engine_unavailable"), "off")
        let other = NSError(domain: "d", code: 1, userInfo: [NSLocalizedDescriptionKey: "broke"])
        XCTAssertEqual(EngineAsk.failure(for: other, words: words).message, "failed: broke")
    }

    func testAnAnswerIsReadFromTheReply() async throws {
        let answer = try await EngineAsk.ask("why", method: "ask", words: words) { method, params in
            XCTAssertEqual(method, "ask")
            XCTAssertEqual(String(decoding: params, as: UTF8.self), #"{"question":"why"}"#)
            return Data(#"{"answer":"because"}"#.utf8)
        }
        XCTAssertEqual(answer, EngineAnswer(answer: "because", provider: nil))
    }
}
