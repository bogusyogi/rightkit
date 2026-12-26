import Foundation
import RightKitEngineClient
import SwiftUI
import XCTest

@testable import RightKitInboxClient

private final class StubEngine: EngineClient, @unchecked Sendable {
    var replies: [String: String] = [:]
    private(set) var sent: [(method: String, params: [String: Any])] = []

    func call(
        _ method: String, params: Data, timeout: Duration?, onEvent: (@Sendable (Data) -> Void)?
    ) async throws -> Data {
        let body = (try? JSONSerialization.jsonObject(with: params)) as? [String: Any]
        sent.append((method, body ?? [:]))
        return Data((replies[method] ?? "{}").utf8)
    }

    func subscribe(_ topics: [String]) -> AsyncThrowingStream<EngineEvent, Error> {
        AsyncThrowingStream { $0.finish() }
    }

    var lifecycle: AsyncStream<EngineLifecycle> { AsyncStream { $0.finish() } }
}

@MainActor
final class NeedsRulesTests: XCTestCase {
    private func loaded(_ rows: String) async -> (NeedsYouModel, StubEngine) {
        let engine = StubEngine()
        engine.replies["needs.list"] = "{\"requests\":[\(rows)]}"
        let model = NeedsYouModel(engine: engine)
        await model.refresh()
        return (model, engine)
    }

    func testOnlyPrivateKindsAreProtectedAndCannotBeSubmitted() async {
        let hidden: Set<NeedsKind> = [.privateInput, .credentialSetup, .paymentMethodSetup, .browserTakeover]
        for kind in NeedsKind.allCases {
            let (model, _) = await loaded("{\"request_id\":\"r\",\"kind\":\"\(kind.rawValue)\"}")
            let request = model.requests[0]
            let expected: NeedsPresentation =
                hidden.contains(kind) ? .protected : kind == .effectApproval ? .approval : .form
            XCTAssertEqual(request.presentation, expected, kind.rawValue)
            XCTAssertEqual(model.canSubmit(request), !hidden.contains(kind), kind.rawValue)
        }
    }

    func testFieldInputAndWhatIsSent() async {
        let (model, engine) = await loaded("""
            {"request_id":"r","revision":2,"kind":"structured-input","schema":{"fields":[
              {"name":"pick","field_type":"boolean","choices":["a"]},
              {"name":"flag","field_type":"boolean","required":true},
              {"name":"path","field_type":"file"},
              {"name":"count","field_type":"number"},
              {"name":"note","field_type":"other"},
              {"name":"empty"}
            ]}}
            """)
        let request = model.requests[0]
        XCTAssertEqual(request.fields.map(\.input), [.choice, .flag, .file, .number, .text, .text])
        XCTAssertFalse(model.canSubmit(request))
        @Bindable var bound = model
        $bound[flag: request, request.fields[1]].wrappedValue = true
        $bound[request, request.fields[2]].wrappedValue = "/tmp/a"
        model[request, request.fields[3]] = "3"
        model[request, request.fields[4]] = "hi"
        XCTAssertTrue(model.canSubmit(request))
        await model.submit(request)
        let fields = engine.sent.first { $0.method == "needs.respond" }?.params["fields"] as? [[String: Any]]
        let expected: [[String: Any]] = [
            ["name": "flag", "value": ["form": "inline", "value": true]],
            ["name": "path", "value": ["form": "reference", "reference": "/tmp/a"]],
            ["name": "count", "value": ["form": "inline", "value": 3]],
            ["name": "note", "value": ["form": "inline", "value": "hi"]],
        ]
        XCTAssertEqual(fields as NSArray?, expected as NSArray)
    }
}

@MainActor
final class InboxRulesTests: XCTestCase {
    private func status(_ extra: String, lastOkAt: Int = 0) throws -> AssistStatus {
        let json = "{\"enabled\":true,\"ready\":true,\"built\":true,\"lastPollAt\":0,\"lastOkAt\":\(lastOkAt)\(extra)}"
        return try JSONDecoder().decode(AssistStatus.self, from: Data(json.utf8))
    }

    func testLoopStateOrder() throws {
        XCTAssertEqual(try status("").loopState(defaultDailyLimit: 200), .waitingForFirstLook)
        XCTAssertEqual(try status("", lastOkAt: 5).loopState(defaultDailyLimit: 200), .looked(at: 5))
        XCTAssertEqual(try status(",\"lastError\":\"daily_cap\"").loopState(defaultDailyLimit: 200), .dailyLimit(200))
        XCTAssertEqual(try status(",\"lastError\":\"x\"").loopState(defaultDailyLimit: 200), .failed("x"))
        let off = "{\"enabled\":false,\"ready\":false,\"built\":true,\"lastPollAt\":0,\"lastOkAt\":0}"
        XCTAssertEqual(try JSONDecoder().decode(AssistStatus.self, from: Data(off.utf8)).loopState(defaultDailyLimit: 200), .off)
    }

    func testRefusalsAndSnoozeLengths() {
        XCTAssertEqual(InboxRefusal(code: "chat_locked"), .notAcceptedHere)
        XCTAssertEqual(InboxRefusal(code: "chat_unidentified"), .notAcceptedHere)
        XCTAssertNil(InboxRefusal(code: "other"))
        XCTAssertEqual(InboxSnoozeChoice.hour.seconds(), 3600)
        XCTAssertEqual(InboxSnoozeChoice.nextWeek.seconds(), 604_800)
    }

    func testOwnerAddressIsTrimmedSentAndCleared() async {
        let engine = StubEngine()
        let model = InboxModel(
            engine: engine,
            wording: InboxWording(friendlyError: { "\($0)" }, describe: { "\($0)" }, startedNotice: { $0 }))
        model.typedAddress = "   "
        XCTAssertFalse(model.canAddOwnerAddress)
        model.typedAddress = " a@b.c "
        XCTAssertTrue(model.canAddOwnerAddress)
        await model.addOwnerAddress()
        XCTAssertEqual(engine.sent.first?.params["address"] as? String, "a@b.c")
        XCTAssertEqual(model.typedAddress, "")
    }

    func testThreadSendAndEmptyRules() async {
        let model = EngineThreadModel(engine: StubEngine(), askMethod: "ask")
        XCTAssertFalse(model.canSend)
        XCTAssertFalse(model.isEmptyThread)
        model.draft = "hi"
        XCTAssertTrue(model.canSend)
        await model.refresh()
        XCTAssertTrue(model.isEmptyThread)
    }

    func testProposedRulesWaitApartFromActiveOnes() async {
        let engine = StubEngine()
        engine.replies["rule.list"] = """
            {"rules":[{"id":"on","revision":1,"sentence":"s","enabled":true,"active":true},
              {"id":"proposed","revision":1,"sentence":"s","enabled":true,"active":false}]}
            """
        let model = InboxModel(
            engine: engine,
            wording: InboxWording(friendlyError: { "\($0)" }, describe: { "\($0)" }, startedNotice: { $0 }))
        await model.refresh()
        XCTAssertEqual(model.waitingRules.map(\.id), ["proposed"])
        XCTAssertEqual(model.activeRules.map(\.id), ["on"])
    }
}
