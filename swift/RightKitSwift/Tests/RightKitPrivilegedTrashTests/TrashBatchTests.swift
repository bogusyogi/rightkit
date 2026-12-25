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

    func testAdministratorsAreThoseInTheAdminGroup() {
        XCTAssertTrue(RightKitTrashService.isAdministrator(0))
        XCTAssertFalse(RightKitTrashService.isAdministrator(uid_t(bitPattern: -2)))
    }
}
#endif
