import Foundation
import RightKitEngineClient
import RightKitHub
import XCTest

@testable import RightKitMonitorClient

/// Holds one made-up notch state; the engine is never asked.
private struct SensorNotch: HubNotchBridge {
    let json: String

    func state() async -> Data? { Data(json.utf8) }
    func command(_ json: Data) async throws {}
    func stateUpdates() -> AsyncStream<Data> { AsyncStream { $0.finish() } }
    func ownerCommand(_ json: Data, timeout: Duration) async throws -> Data { Data() }
}

private struct SilentEngine: EngineClient {
    func call(
        _ method: String, params: Data, timeout: Duration?, onEvent: (@Sendable (Data) -> Void)?
    ) async throws -> Data { Data() }
    func subscribe(_ topics: [String]) -> AsyncThrowingStream<EngineEvent, Error> {
        AsyncThrowingStream { $0.finish() }
    }
    var lifecycle: AsyncStream<EngineLifecycle> { AsyncStream { $0.finish() } }
}

final class MonitorReadingsTests: XCTestCase {
    private func sample(ts: Double, memTotal: Double, netDown: Double) -> MonSample {
        MonSample(
            ts: ts, cpu: 1, memUsed: 3, memTotal: memTotal, swapUsed: 1, swapTotal: 8, pressure: nil, netDown: netDown,
            netUp: nil)
    }

    func testChartTops() {
        let window = MonWindow(samples: [sample(ts: 0, memTotal: 16, netDown: 10)], start: 0, end: 10, short: false)
        XCTAssertEqual(MonChartLines(window: window, bins: 2, memoryTotal: 16, networkFloor: 100_000).memoryTop, 16)
        let unknown = MonChartLines(window: window, bins: 2, memoryTotal: nil, networkFloor: 100_000)
        XCTAssertEqual(unknown.memoryTop, 5)
        XCTAssertEqual(unknown.networkTop, 100_000)
    }

    func testBatteryParts() throws {
        let json = #"{"percent":79.6,"charging":false,"watts":-2.5,"minutes":125}"#
        let battery = try JSONDecoder().decode(MonSystemReadings.Battery.self, from: Data(json.utf8))
        XCTAssertEqual(
            battery.parts,
            [.charge(percent: 80), .power(watts: -2.5), .remaining(hours: 2, minutes: 5, toFull: false)])
    }

    @MainActor
    func testSensorRowsSayWhenTheCpuTemperatureIsMissing() async {
        let json = #"{"system":{"temperatures":[{"name":"SSD","celsius":40},{"name":"GPU","celsius":50}]}}"#
        let model = MonitorModel(
            engine: SilentEngine(), notch: SensorNotch(json: json),
            copy: MonitorCopy(
                askingToQuit: "", quitDone: "", quitNotConfirmed: "", forceQuitDone: "", forceQuitNotConfirmed: "",
                describeError: { _ in "" }))
        await model.readNotch()
        let names = model.sensorReadings(expectsCpuTemperature: true).map { row -> String in
            switch row {
            case .cpuTemperatureMissing: return "missing"
            case .temperature(let name, _): return name
            default: return "other"
            }
        }
        XCTAssertEqual(names, ["missing", "GPU", "SSD"])
        XCTAssertEqual(model.sensorReadings(expectsCpuTemperature: false).count, 2)
    }
}
