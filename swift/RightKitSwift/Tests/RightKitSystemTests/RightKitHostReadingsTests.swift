#if os(macOS)
import Combine
import XCTest

import RightKitSystem

final class RightKitHostReadingsTests: XCTestCase {
    func testTheCPUMeterReadsBetweenReadings() {
        var meter = RightKitHostStats.CPUMeter()
        XCTAssertEqual(meter.sample(.init(busy: 1, idle: 3)), .busy(0.25))
        XCTAssertEqual(meter.sample(.init(busy: 4, idle: 4)), .busy(0.75))
        XCTAssertEqual(meter.sample(.init(busy: 4, idle: 4)), .unchanged)
        XCTAssertEqual(meter.sample(nil), .unavailable)
    }

    func testTheOccasionalCountWaitsItsInterval() {
        let latest = RightKitLatestReading()
        var counted = 0
        var sampler = RightKitPublishingSampler(
            sampler: RightKitSystemSampler(
                network: RightKitNetworkThroughput(storeName: "test.readings", wifiLabel: "w", ethernetLabel: "e"),
                fanName: { "\($0)" }, report: { _, _ in }),
            latest: latest, occasional: { _ in counted += 1 })
        let start = Date()
        _ = sampler.sample(now: start, detail: false)
        _ = sampler.sample(now: start.addingTimeInterval(899), detail: false)
        XCTAssertEqual(counted, 1)
        _ = sampler.sample(now: start.addingTimeInterval(901), detail: false)
        XCTAssertEqual(counted, 2)
        XCTAssertTrue(latest.current.isEmpty)
    }

    @MainActor
    func testAGrantSwitchTurningOnReadsTheEngineGrants() async {
        let asked = expectation(description: "engine asked")
        let list = RightKitPermissionList(helper: RightKitLoginItem(), rows: { [] }, engine: { method, _ in
            if method == "screen.permissions.status" { asked.fulfill() }
            return nil
        })
        let on = CurrentValueSubject<Bool, Never>(false)
        list.requestEngineGrants(whenTurnedOn: [on])
        on.send(true)
        await fulfillment(of: [asked], timeout: 2)
    }
}
#endif
