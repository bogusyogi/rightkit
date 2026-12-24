import Foundation
import RightKitHub

/// The lines of the three history charts, in slots, and the tops of their axes.
public struct MonChartLines: Sendable {
    public let cpu: [Double?]
    public let memory: [Double?]
    public let swap: [Double?]
    public let netDown: [Double?]
    public let netUp: [Double?]
    /// The memory size, or a round value above the lines when the size is unknown.
    public let memoryTop: Double
    /// A round value above the lines, at least the floor the host gives.
    public let networkTop: Double

    public init(window: MonWindow, bins: Int, memoryTotal: Double?, networkFloor: Double) {
        cpu = window.bins(count: bins) { $0.cpu }
        memory = window.bins(count: bins) { $0.memUsed }
        swap = window.bins(count: bins) { $0.swapUsed }
        netDown = window.bins(count: bins) { $0.netDown }
        netUp = window.bins(count: bins) { $0.netUp }
        let total = memoryTotal ?? 0
        memoryTop = total > 0 ? total : MonAxis.niceMax((memory + swap).compactMap { $0 }.max() ?? 0)
        networkTop = MonAxis.niceMax(max(networkFloor, (netDown + netUp).compactMap { $0 }.max() ?? 0))
    }
}

/// One row of the sensor list. The host words it.
public enum MonSensorReading: Sendable {
    /// The machine reports no sensors at all.
    case unavailable
    case battery(MonSystemReadings.Battery)
    /// Other sensors are read, but none of them is the CPU temperature.
    case cpuTemperatureMissing
    case fanSpeed(name: String, rpm: Double)
    case fanPercent(name: String, percent: Double)
    case temperature(name: String, celsius: Double)
}

extension MonitorModel {
    public func chartLines(_ window: MonWindow, bins: Int, networkFloor: Double) -> MonChartLines {
        MonChartLines(window: window, bins: bins, memoryTotal: latest?.memTotal, networkFloor: networkFloor)
    }

    /// The history of one value as a chart series of fixed slots.
    public func series(minutes: Int, pick: (MonSample) -> Double?) -> HubSeries {
        var series = HubSeries(capacity: MonMetricsStore.slotCount(minutes: minutes))
        for slot in binnedSlots(minutes: minutes, pick: pick) {
            series.append(slot.value, at: slot.time)
        }
        return series
    }

    /// The live reading, or the last sample before there is one.
    public var cpuNow: Double? { status?.cpu ?? latest?.cpu }

    public var pressure: String? { status?.pressure ?? latest?.pressure }

    public var swap: MonSwap {
        MonSwap(used: status?.swapUsed ?? latest?.swapUsed, total: status?.swapTotal ?? latest?.swapTotal)
    }

    public var netDownNow: Double? { latest?.netDown ?? system?.network?.down }

    /// The upload rate of the last sample, or the notch's reading with the kind of its interface.
    public var netUpNow: (rate: Double, kind: String?)? {
        if let up = latest?.netUp { return (up, nil) }
        return system?.network.map { ($0.up, $0.kind) }
    }

    public var fanCount: Int { system?.fans?.filter { $0.rpm != nil || $0.percent != nil }.count ?? 0 }

    public var temperatureCount: Int { system?.temperatures?.count ?? 0 }

    public var sensorCount: Int { fanCount + temperatureCount + (system?.battery != nil ? 1 : 0) }

    /// The battery, the fans, then the temperatures by name. `expectsCpuTemperature` adds a row when none is read.
    public func sensorReadings(expectsCpuTemperature: Bool) -> [MonSensorReading] {
        var rows: [MonSensorReading] = []
        if sensorCount == 0 { rows.append(.unavailable) }
        if let battery = system?.battery { rows.append(.battery(battery)) }
        let temperatures = system?.temperatures ?? []
        if expectsCpuTemperature && sensorCount > 0
            && !temperatures.contains(where: { MonSensorRules.isCpuTemperature($0.name) }) {
            rows.append(.cpuTemperatureMissing)
        }
        for fan in system?.fans ?? [] {
            if let rpm = fan.rpm {
                rows.append(.fanSpeed(name: fan.name, rpm: rpm))
            } else if let percent = fan.percent {
                rows.append(.fanPercent(name: fan.name, percent: percent))
            }
        }
        return rows + temperatures.sorted { $0.name < $1.name }.map { .temperature(name: $0.name, celsius: $0.celsius) }
    }

    /// The first rows, or all of them once the user asked.
    public func shown(_ rows: [MonProcess]) -> [MonProcess] {
        showAll ? rows : Array(rows.prefix(Self.rowLimit))
    }
}
