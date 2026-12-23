import XCTest
@testable import RightKitAgentLoop

final class BudgetLedgerTests: XCTestCase {
    private var directory: URL!
    private var file: URL { directory.appendingPathComponent("budget.json") }

    private let wording = AgentWording(
        endpointNotWebAddress: "a", endpointNotHTTPS: "b", couldNotReach: "c", connectionEnded: "d",
        noHTTPAnswer: "e", requestNotBuilt: "f", noContentInAnswer: "g", noChoicesInAnswer: "h",
        capsInvalid: "i", capsMissing: "j", overDailyCap: "k", overMonthlyCap: "l",
        recordNotSaved: "m", recordUnreadable: "n")

    override func setUpWithError() throws {
        directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        try setMode(0o700, directory)
        try FileManager.default.removeItem(at: directory)
    }

    private func setMode(_ mode: Int, _ url: URL) throws {
        try FileManager.default.setAttributes([.posixPermissions: mode], ofItemAtPath: url.path)
    }

    private func ledger() -> BudgetLedger {
        BudgetLedger(directory: directory, fileName: "budget.json", wording: wording)
    }

    func testAMissingRecordIsFresh() async throws {
        let ledger = ledger()
        let unreadable = await ledger.snapshot().unreadable
        XCTAssertFalse(unreadable)
        try await ledger.setCaps(dailyCents: 100, monthlyCents: 100)
        _ = try await ledger.reserve(micro: 1)
    }

    func testACorruptRecordRefusesAndIsKeptUntilReset() async throws {
        let bad = Data("{not json".utf8)
        try bad.write(to: file)
        let ledger = ledger()
        await assertRefuses(ledger)
        XCTAssertEqual(try Data(contentsOf: file), bad)

        try await ledger.resetUnreadable()
        let aside = try FileManager.default.contentsOfDirectory(at: directory, includingPropertiesForKeys: nil)
            .filter { $0.lastPathComponent.hasPrefix("budget.json.unreadable-") }
        XCTAssertEqual(aside.count, 1)
        XCTAssertEqual(try aside.first.map { try Data(contentsOf: $0) }, bad)
    }

    /// A directory where the file should be: it exists and cannot be read, whoever runs the test.
    func testAnUnreadableRecordRefuses() async throws {
        try FileManager.default.createDirectory(at: file, withIntermediateDirectories: false)
        await assertRefuses(ledger())
    }

    func testAFailedSettleThrowsAndStaysCounted() async throws {
        let ledger = ledger()
        try await ledger.setCaps(dailyCents: 100, monthlyCents: 100)
        let id = try await ledger.reserve(micro: 500)
        try setMode(0o500, directory)

        do { try await ledger.settle(id, actualMicro: 10); XCTFail("settle hid the write failure") } catch {}
        do { try await ledger.release(id); XCTFail("release hid the write failure") } catch {}
        let held = await ledger.snapshot().spentTodayMicro
        XCTAssertEqual(held, 500)
        let afterRestart = await self.ledger().snapshot().spentTodayMicro
        XCTAssertEqual(afterRestart, 500)

        try setMode(0o700, directory)
        try await ledger.settle(id, actualMicro: 10)
        let settled = await self.ledger().snapshot().spentTodayMicro
        XCTAssertEqual(settled, 10)
    }

    private func assertRefuses(_ ledger: BudgetLedger, file: StaticString = #filePath, line: UInt = #line) async {
        let unreadable = await ledger.snapshot().unreadable
        XCTAssertTrue(unreadable, file: file, line: line)
        do {
            try await ledger.setCaps(dailyCents: 100, monthlyCents: 100)
            XCTFail("setCaps replaced a bad record", file: file, line: line)
        } catch {}
        do {
            _ = try await ledger.reserve(micro: 1)
            XCTFail("reserve spent against a bad record", file: file, line: line)
        } catch {}
    }
}
