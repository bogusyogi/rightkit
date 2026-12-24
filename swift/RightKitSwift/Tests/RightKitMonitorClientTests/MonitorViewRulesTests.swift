import Foundation
import XCTest
@testable import RightKitMonitorClient

final class MonitorViewRulesTests: XCTestCase {
    private func sample(_ cpu: Double, disk: Double?) -> MonProcSample {
        MonProcSample(cpu: cpu, memory: cpu * 2, disk: disk, total: nil, members: "1", at: Date())
    }

    func testOrderKindFollowsTheKeyAndDirection() {
        XCTAssertEqual(MonOrderKind(sort: .name, dir: .asc), .aToZ)
        XCTAssertEqual(MonOrderKind(sort: .name, dir: .desc), .zToA)
        XCTAssertEqual(MonOrderKind(sort: .started, dir: .desc), .newestFirst)
        XCTAssertEqual(MonOrderKind(sort: .started, dir: .asc), .oldestFirst)
        XCTAssertEqual(MonOrderKind(sort: .memory, dir: .desc), .highestFirst)
        XCTAssertEqual(MonOrderKind(sort: .cpu, dir: .asc), .lowestFirst)
    }

    func testAnUnreportedPressureIsOk() {
        XCTAssertEqual(MonLevel.reported(pressure: nil), .ok)
        XCTAssertEqual(MonLevel.reported(pressure: "critical"), .bad)
    }

    func testSummaryCoversEveryLineAndKeepsGaps() {
        let summary = MonSeriesSummary([[1, 5, nil], [nil, nil, nil], [3, 2, 4]])
        XCTAssertEqual(summary?.low, 1)
        XCTAssertEqual(summary?.high, 5)
        XCTAssertEqual(summary?.latest, [5, nil, 4])
        XCTAssertNil(MonSeriesSummary([[nil]]))
    }

    func testRangeOfASeries() {
        XCTAssertEqual(MonSeriesRange([3, 9, 4]), MonSeriesRange([9, 3, 4]))
        XCTAssertEqual(MonSeriesRange([3, 9, 4]).latest, 4)
        XCTAssertEqual(MonSeriesRange([]).high, 0)
    }

    func testHistoryNeedsTwoReadings() {
        XCTAssertNil(MonProcHistory([sample(1, disk: 1)]))
        let one = MonProcHistory([sample(1, disk: nil), sample(2, disk: 5)])
        XCTAssertEqual(one?.cpu, [1, 2])
        XCTAssertEqual(one?.memory, [2, 4])
        XCTAssertNil(one?.disk)
        XCTAssertEqual(MonProcHistory([sample(1, disk: 4), sample(2, disk: 5)])?.disk, [4, 5])
    }
}
