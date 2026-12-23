import XCTest
@testable import RightKitStore

@MainActor
private final class FakeHost: DictationCommandHost {
    var commandSessionID: String? = "current"
    var isRecording = false
    var hasCancellableWork = false
    var queued: [DictationCommand] = []
    var acknowledged: [UUID] = []
    var snapshot = DictationSnapshot()
    var calls: [String] = []
    func claimCommands() -> [DictationCommand] { queued }
    func acknowledgeCommands(_ requestIDs: [UUID]) { acknowledged += requestIDs }
    func writeSnapshot(_ mutate: (inout DictationSnapshot) -> Void) { mutate(&snapshot) }
    func startDictation(source: String) async throws { calls.append("start") }
    func stopDictation(source: String) async throws { calls.append("stop") }
    func cancelDictation(source: String) async throws { calls.append("cancel") }
    func traceCommand(_ event: String, fields: [String: Any]) {}
}

final class DictationRulesTests: XCTestCase {
    @MainActor
    func testStaleSessionAndIdleStopRunNothingAndAreAcknowledged() async {
        let host = FakeHost()
        host.queued = [
            DictationCommand(action: .cancel, source: "t", expectedSessionID: "old"),
            DictationCommand(action: .stopAndCopy, source: "t"),
        ]
        await DictationCommandRunner.drain(host)
        XCTAssertEqual(host.calls, [])
        XCTAssertEqual(host.acknowledged, host.queued.map(\.requestID))
        XCTAssertEqual(host.snapshot.errorCode, "not_recording")
    }

    func testOnlyTheLatestReadyResultIsConfirmed() {
        let id = UUID()
        let snapshot = DictationSnapshot(sessionID: "s", phase: .ready, resultID: id)
        XCTAssertEqual(DictationResultRules.copyResultID(snapshot: snapshot, latestResultID: id, latestSessionID: "s"), id)
        XCTAssertNil(DictationResultRules.confirmedCopySessionID(
            transcript: "other", recordingID: id.uuidString, snapshot: snapshot,
            latestTranscript: "text", latestResultID: id, latestSessionID: "s"
        ))
    }

    func testPendingActionIsTakenOnceAndExpires() throws {
        let suite = NSTemporaryDirectory() + "pending-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let slot = PendingActionSlot(defaults: defaults, actionKey: "a", savedAtKey: "t", maxAge: 60)
        slot.save("go")
        XCTAssertEqual(slot.take(), "go")
        XCTAssertNil(slot.take())
        slot.save("go", now: Date(timeIntervalSinceNow: -61))
        XCTAssertNil(slot.take())
    }

    func testImportCopyKeepsTheSource() throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: root) }
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        let source = root.appendingPathComponent("a.wav")
        try Data([1, 2]).write(to: source)
        let copy = try ProtectedFileImport.copy(source, into: root.appendingPathComponent("in"))
        XCTAssertEqual(try Data(contentsOf: copy), Data([1, 2]))
        XCTAssertTrue(FileManager.default.fileExists(atPath: source.path))
    }
}
