import XCTest
import RightKitStore
@testable import RightKitVoiceCommand

private enum Reason: String { case disabled, visibility, unavailable }
private struct ReasonError: Error, Equatable { let reason: Reason }
private struct Rejected: Error {}
private struct Mapped: Error, Equatable { let error: DictationStopRequestError }

@MainActor
final class DictationHostGlueTests: XCTestCase {
    func testOnlyANamedReasonLetsAForegroundStartCarryOn() {
        let named = DictationSurfaceFailure.classify(
            unavailableReason: "visibility", fallback: Reason.unavailable, error: { ReasonError(reason: $0) })
        XCTAssertTrue(named.canDegrade)
        XCTAssertEqual(named.reason, "visibility")
        XCTAssertEqual(named.error as? ReasonError, ReasonError(reason: .visibility))
        let other = DictationSurfaceFailure.classify(
            unavailableReason: nil, fallback: Reason.unavailable, error: { ReasonError(reason: $0) })
        XCTAssertFalse(other.canDegrade)
        XCTAssertEqual(other.reason, "unexpected")
        XCTAssertEqual(other.error as? ReasonError, ReasonError(reason: .unavailable))
        XCTAssertTrue(DictationSurfaceFailure.allowsForegroundContinuation(reason: "visibility"))
        XCTAssertFalse(DictationSurfaceFailure.allowsForegroundContinuation(reason: "disabled"))
    }

    func testStopReadsTheStateBeforeItSends() async throws {
        var log: [String] = []
        let command = DictationCommand(action: .stopAndCopy, source: "test", expectedSessionID: nil)
        let text = try await DictationIntentCommands.stop(
            baseline: { log.append("baseline"); return nil },
            submit: { log.append("submit"); return command },
            rejected: Rejected(),
            wait: { _, _ in log.append("wait"); return "text" },
            failure: { Mapped(error: $0) })
        XCTAssertEqual(text, "text")
        XCTAssertEqual(log, ["baseline", "submit", "wait"])
    }

    func testAStopTheAppTakesItselfIsRefused() async {
        do {
            _ = try await DictationIntentCommands.stop(
                baseline: { nil }, submit: { nil }, rejected: Rejected(),
                wait: { _, _ in "" }, failure: { Mapped(error: $0) })
            XCTFail("nothing was queued to wait for")
        } catch {
            XCTAssertTrue(error is Rejected)
        }
    }

    func testHistoryReloadsBeforeItSyncs() async {
        var log: [String] = []
        await DictationPostStopSync.request(
            sessionID: "s", owner: "o",
            inBackground: { name, work in
                log.append("begin:\(name)")
                await work()
                log.append("end")
            },
            rehydrate: { log.append("rehydrate") },
            sync: {
                log.append("sync")
                return DictationSyncReport(status: "ready", uploaded: 1, downloaded: 2)
            },
            trace: { event, _ in log.append(event) }
        ).value
        XCTAssertEqual(log, [
            "post_stop_sync_requested", "begin:post-stop-sync", "rehydrate", "sync",
            "post_stop_sync_completed", "end",
        ])
    }
}
