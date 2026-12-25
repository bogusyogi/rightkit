#if os(macOS)
import XCTest
@testable import RightKitPrivilegedTrash

final class TrashBatchTests: XCTestCase {
    private final class Log: @unchecked Sendable {
        var events: [RightKitTrashServiceEvent] = []
    }

    private let words = RightKitTrashServiceWords(
        notYourTrash: "not yours", noFreeName: "no name", ownershipIncomplete: { _, _ in "" })

    /// The reply to a batch of one path, from a caller whose host refuses nothing.
    private func reply(to path: String, administrator: Bool, log: Log) -> [[String: String]] {
        let batch = RightKitTrashService.Batch(
            callerUID: getuid(), words: words, refusal: { _ in nil }, event: { log.events.append($0) },
            administrator: { _ in administrator }, trashDirectory: { _ in ("/nowhere", 0) })
        var rows: [[String: String]] = []
        batch.moveToTrash(paths: [path], forUser: getuid()) { rows = $0 }
        return rows
    }

    func testACallerWhoIsNotAnAdministratorMovesNothing() {
        let log = Log()
        let rows = reply(to: "/Library/Caches/x", administrator: false, log: log)

        XCTAssertEqual(rows.map { $0["status"] }, ["refused"])
        XCTAssertEqual(rows.map { $0["detail"] }, ["not yours"])
        guard case .batchRefused = log.events.first else { return XCTFail("the batch was not refused") }
    }

    func testThePolicyAppliesWhenTheHostRefusesNothing() {
        let log = Log()
        let rows = reply(to: "/Users/someone/file", administrator: true, log: log)

        XCTAssertEqual(rows.map { $0["status"] }, ["refused"])
        XCTAssertEqual(rows.map { $0["detail"] }, ["policy: outsideAllowedLocations"])
    }

    private final class Flag: @unchecked Sendable {
        private let lock = NSLock()
        private var value = false
        var isSet: Bool { lock.withLock { value } }
        func set() { lock.withLock { value = true } }
    }

    /// The client gives up while the batch runs: its connection lets go, the batch does not.
    func testABatchInFlightKeepsTheServiceUp() {
        let exited = Flag()
        let exitedMidBatch = Flag()
        let expiry = expectation(description: "exits after the batch")
        let idle = RightKitTrashService.IdleExit(delay: 0.05, queue: DispatchQueue(label: "idle")) {
            exited.set()
            expiry.fulfill()
        }
        idle.hold()
        let batch = RightKitTrashService.Batch(
            callerUID: getuid(), words: words,
            refusal: { _ in
                idle.release()
                Thread.sleep(forTimeInterval: 0.3)
                if exited.isSet { exitedMidBatch.set() }
                return "no"
            },
            event: { _ in }, administrator: { _ in true }, trashDirectory: { _ in ("/nowhere", 0) },
            idle: idle)

        batch.moveToTrash(paths: ["/Library/Caches/x"], forUser: getuid()) { _ in }

        XCTAssertFalse(exitedMidBatch.isSet)
        wait(for: [expiry], timeout: 5)
    }

    func testAdministratorsAreThoseInTheAdminGroup() {
        XCTAssertTrue(RightKitTrashService.isAdministrator(0))
        XCTAssertFalse(RightKitTrashService.isAdministrator(uid_t(bitPattern: -2)))
    }
}
#endif
