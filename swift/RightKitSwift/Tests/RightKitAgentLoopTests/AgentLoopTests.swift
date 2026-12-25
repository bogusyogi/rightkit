import XCTest
@testable import RightKitAgentLoop
import RightKitPresentation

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

    /// The model and `AgentTools.run` agree on these names and arguments, so the text is pinned.
    func testToolNamesAndSchemasAreExact() {
        let specs = AgentToolDescriptions(
            computersList: "", chatList: "", chatRead: "", chatSend: "", sendText: "", sendFiles: "", threadRead: "",
            queueTask: "", computerID: "A computer id from computers_list", chatID: "A chat id from chat_list",
            turnLimit: "How many turns, 1 to 20", fileIDs: "File ids listed with the owner's message",
            taskText: "The task in the owner's words").specs
        XCTAssertEqual(specs.map(\.name), [
            "computers_list", "chat_list", "chat_read", "chat_send",
            "send_text", "send_files", "thread_read", "queue_task",
        ])
        XCTAssertEqual(specs.map(\.schemaJSON), [
            #"{"type":"object","properties":{},"additionalProperties":false}"#,
            #"{"type":"object","properties":{"computer":{"type":"string","description":"A computer id from computers_list"}},"required":["computer"],"additionalProperties":false}"#,
            #"{"type":"object","properties":{"computer":{"type":"string"},"chat":{"type":"string","description":"A chat id from chat_list"},"limit":{"type":"integer","description":"How many turns, 1 to 20"}},"required":["computer","chat"],"additionalProperties":false}"#,
            #"{"type":"object","properties":{"computer":{"type":"string"},"chat":{"type":"string"},"text":{"type":"string"}},"required":["computer","chat","text"],"additionalProperties":false}"#,
            #"{"type":"object","properties":{"computer":{"type":"string"},"text":{"type":"string"}},"required":["computer","text"],"additionalProperties":false}"#,
            #"{"type":"object","properties":{"computer":{"type":"string"},"files":{"type":"array","items":{"type":"string"},"description":"File ids listed with the owner's message"}},"required":["computer","files"],"additionalProperties":false}"#,
            #"{"type":"object","properties":{},"additionalProperties":false}"#,
            #"{"type":"object","properties":{"text":{"type":"string","description":"The task in the owner's words"},"act":{"type":"boolean"}},"required":["text","act"],"additionalProperties":false}"#,
        ])
    }

    func testATurnSplitsIntoPromptStepsDetailsAndWhatIsShown() throws {
        let rows = ResponseContent.rows([])
        let group = try XCTUnwrap(AgentTurnGroup.grouped([
            AgentEntry(kind: .owner, text: "ask", turnID: "t"),
            AgentEntry(kind: .step, text: "step", turnID: "t", callID: "c"),
            AgentEntry(kind: .result, text: "detail", turnID: "t", callID: "c", presentation: rows),
            AgentEntry(kind: .note, text: "note", turnID: "t", callID: "c"),
            AgentEntry(kind: .stopped, text: "stopped", turnID: "t"),
        ]).first)
        XCTAssertEqual(group.prompts.map(\.text), ["ask"])
        XCTAssertEqual(group.shown.map(\.text), ["note"])
        XCTAssertEqual(group.step(of: group.shown[0])?.text, "step")
        XCTAssertEqual(group.details(of: group.steps[0]).map(\.text), ["detail"])
        XCTAssertTrue(group.finishedWithoutReply(.finished))
        XCTAssertFalse(group.finishedWithoutReply(.failed))
    }
}
