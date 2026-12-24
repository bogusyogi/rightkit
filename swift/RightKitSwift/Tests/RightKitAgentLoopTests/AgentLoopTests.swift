import XCTest
@testable import RightKitAgentLoop

final class AgentLoopTests: XCTestCase {
    private func exchange(_ id: String, steps: Int) -> [AgentTurn] {
        var turns: [AgentTurn] = [.user(id)]
        for step in 0..<steps {
            let call = AgentToolCall(id: "\(id)-\(step)", name: "read", argumentsJSON: "{}")
            turns.append(.assistant(text: "", calls: [call]))
            turns.append(.toolResult(callID: call.id, name: call.name, text: "ok"))
        }
        return turns
    }

    private func assertPaired(_ turns: [AgentTurn], file: StaticString = #filePath, line: UInt = #line) {
        var calls: [String] = [], results: [String] = []
        for turn in turns {
            if case .assistant(_, let made) = turn { calls += made.map(\.id) }
            if case .toolResult(let id, _, _) = turn { results.append(id) }
        }
        XCTAssertEqual(calls, results, file: file, line: line)
        guard case .user = turns.first else { return XCTFail("does not start at an owner message", file: file, line: line) }
    }

    func testTrimmingDropsOnlyWholeExchanges() throws {
        let turns = exchange("a", steps: 10) + exchange("b", steps: 10)
        let kept = try AgentLoop.trimmed(turns)
        XCTAssertEqual(kept.count, 21)
        assertPaired(kept)
    }

    func testAnActiveExchangeLongerThanTheWindowIsKeptWhole() throws {
        let kept = try AgentLoop.trimmed(exchange("a", steps: 1) + exchange("b", steps: 20))
        XCTAssertEqual(kept.count, 41)
        assertPaired(kept)
    }

    func testAnExchangePastTheLimitIsATypedError() {
        let turns = exchange("a", steps: 60)
        XCTAssertThrowsError(try AgentLoop.trimmed(turns)) { error in
            XCTAssertEqual(error as? AgentHistoryTooLong,
                           AgentHistoryTooLong(turns: 121, limit: AgentLoop.maxExchangeTurns))
        }
    }

    func testToolSchemasStayValidWithQuotesInTheNotes() throws {
        let specs = AgentToolDescriptions(
            computersList: "", chatList: "", chatRead: "", chatSend: "", sendText: "", sendFiles: "", threadRead: "",
            queueTask: "", computerID: #"An "id""#, chatID: "a/b", turnLimit: "", fileIDs: "", taskText: "").specs
        XCTAssertEqual(specs.count, 8)
        for spec in specs {
            XCTAssertNoThrow(try JSONSerialization.jsonObject(with: Data(spec.schemaJSON.utf8)), spec.name)
        }
        XCTAssertTrue(specs[2].schemaJSON.contains(#""description":"a/b""#))
    }
}
