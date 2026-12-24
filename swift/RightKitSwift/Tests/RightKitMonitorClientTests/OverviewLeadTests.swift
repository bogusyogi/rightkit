import XCTest
@testable import RightKitMonitorClient

final class OverviewLeadTests: XCTestCase {
    private func lead(
        hasStatus: Bool = true, memory: MonLevel = .ok, cpu: MonLevel = .ok, disk: MonLevel = .ok, swapBusy: Bool = false,
        canClear: Bool = false, scanned: Bool = true, updates: Bool = false
    ) -> OvLead {
        OvLead.choose(
            hasStatus: hasStatus, memory: memory, cpu: cpu, disk: disk, swapBusy: swapBusy,
            canClear: canClear, cleanupScanned: scanned, hasUpdates: updates)
    }

    func testWorstIssueLeadsAndTheFirstWinsATie() {
        XCTAssertEqual(lead(hasStatus: false, memory: .bad).subject, .reading)
        XCTAssertEqual(lead(memory: .warn, disk: .bad).subject, .disk)
        XCTAssertEqual(lead(cpu: .warn, swapBusy: true).subject, .cpu)
        XCTAssertEqual(lead(swapBusy: true).level, .warn)
    }

    func testActions() {
        XCTAssertEqual(lead(disk: .warn, canClear: true).actions, [.openStorage, .clear])
        XCTAssertEqual(lead(scanned: false, updates: true).actions, [.scan, .updateApps])
        XCTAssertEqual(lead(canClear: true).actions, [.review])
        XCTAssertEqual(lead().actions, [])
    }

    func testSwap() {
        XCTAssertEqual(MonSwap(used: 3, total: nil), .unknown)
        XCTAssertEqual(MonSwap(used: 0, total: 0), .none)
        XCTAssertEqual(MonSwap(used: 3, total: 8), .space(used: 3, total: 8))
    }
}
