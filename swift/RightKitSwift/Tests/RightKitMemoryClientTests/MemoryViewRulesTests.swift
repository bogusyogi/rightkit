import Foundation
import RightKitEngineClient
import XCTest
@testable import RightKitMemoryClient

/// Answers from a table. While `hold` is set a call waits for it to finish, so a test can look at a busy model.
private final class ScriptedEngine: EngineClient, @unchecked Sendable {
    var replies: [String: String] = [:]
    var hold: AsyncStream<Void>?
    var fails = false

    func call(
        _ method: String, params: Data, timeout: Duration?, onEvent: (@Sendable (Data) -> Void)?
    ) async throws -> Data {
        if let hold { for await _ in hold {} }
        if fails { throw EngineError(code: "refused", message: "refused", retryable: false) }
        return Data((replies[method] ?? "{}").utf8)
    }

    func subscribe(_ topics: [String]) -> AsyncThrowingStream<EngineEvent, Error> {
        AsyncThrowingStream { $0.finish() }
    }

    var lifecycle: AsyncStream<EngineLifecycle> { AsyncStream { $0.finish() } }
}

@MainActor
final class MemoryViewRulesTests: XCTestCase {
    private func sync(_ engine: ScriptedEngine) -> MemorySyncModel {
        MemorySyncModel(
            engine: engine,
            methods: MemorySyncMethods(
                status: "status", devices: "devices", keyCreate: "keyCreate", keyRequest: "keyRequest",
                keyAccept: "keyAccept", keyShow: "keyShow", keyApprove: "keyApprove", consent: "consent",
                revoke: "revoke"),
            notes: MemorySyncNotes(
                keyMade: "", keyInstalled: "", keyNotTypedYet: "", approved: "", revokeNotified: "",
                revokeNotAnswered: ""))
    }

    private func assertGuards(
        _ model: MemorySyncModel, request: Bool, finish: Bool, approve: Bool, revoke: Bool,
        file: StaticString = #filePath, line: UInt = #line
    ) {
        XCTAssertEqual(model.canRequestKey, request, "request", file: file, line: line)
        XCTAssertEqual(model.canFinishKey, finish, "finish", file: file, line: line)
        XCTAssertEqual(model.canApprove, approve, "approve", file: file, line: line)
        XCTAssertEqual(model.canRevoke, revoke, "revoke", file: file, line: line)
    }

    func testAKeyIsNeededOnlyWhenTheServiceSaysSo() async {
        let engine = ScriptedEngine()
        let model = sync(engine)
        XCTAssertFalse(model.needsKey)
        engine.replies["status"] = #"{"enabled":true,"keyEnrolled":false,"families":[],"consent":[]}"#
        await model.load()
        XCTAssertTrue(model.needsKey)
        engine.replies["status"] = #"{"enabled":true,"keyEnrolled":true,"families":[],"consent":[]}"#
        await model.load()
        XCTAssertFalse(model.needsKey)
    }

    func testKeyStepsNeedTheirComputerOrTypedCode() {
        let model = sync(ScriptedEngine())
        assertGuards(model, request: false, finish: false, approve: false, revoke: false)
        model.device = "other"
        assertGuards(model, request: true, finish: false, approve: false, revoke: true)
        model.device = ""
        model.typed = "code"
        assertGuards(model, request: false, finish: true, approve: true, revoke: false)
    }

    func testNoKeyStepStartsWhileAnotherRuns() async {
        for fails in [false, true] {
            let engine = ScriptedEngine()
            let (hold, release) = AsyncStream<Void>.makeStream()
            engine.hold = hold
            engine.fails = fails
            engine.replies["keyShow"] = #"{"device":"other","code":"code"}"#
            let model = sync(engine)
            model.device = "other"
            model.typed = "code"
            let running = Task { await model.checkAsking() }
            while !model.busy { await Task.yield() }
            assertGuards(model, request: false, finish: false, approve: false, revoke: false)
            release.finish()
            await running.value
            XCTAssertFalse(model.busy)
            assertGuards(model, request: true, finish: true, approve: true, revoke: true)
        }
    }

    func testOnlyTheHoldingStateHoldsTheDuty() throws {
        func lease(_ state: String) throws -> MemorySyncLease {
            try JSONDecoder().decode(MemorySyncLease.self, from: Data(#"{"state":"\#(state)","epoch":1}"#.utf8))
        }
        XCTAssertTrue(try lease("holding").holdsDuty)
        XCTAssertFalse(try lease("standby").holdsDuty)
        XCTAssertFalse(try lease("").holdsDuty)
    }

    func testReviewChoicesKeepTheirWireWords() {
        for word in ["keep", "correct", "drop", "later"] {
            XCTAssertEqual(MemoryReviewChoice(wire: word).wire, word)
        }
        XCTAssertEqual(MemoryReviewChoice(wire: "later"), .other("later"))
    }

    func testAMissingCountIsAnUnreadStoreNotZero() {
        XCTAssertEqual(MemoryOpenConditions(count: 0, error: nil), .open(0))
        XCTAssertEqual(MemoryOpenConditions(count: nil, error: "locked"), .unreadable(error: "locked"))
    }

    func testAvailabilityWordsAreTypedAndAnUnknownOneIsKept() throws {
        func kind(_ state: String) throws -> MemoryAvailabilityState {
            try JSONDecoder().decode(
                MemoryAvailability.self, from: Data(#"{"state":"\#(state)","reason":""}"#.utf8)).kind
        }
        XCTAssertEqual(try kind("ok"), .ok)
        XCTAssertEqual(try kind("temporary"), .temporary)
        XCTAssertEqual(try kind("fault"), .fault)
        XCTAssertEqual(try kind("later"), .other("later"))
    }
}
