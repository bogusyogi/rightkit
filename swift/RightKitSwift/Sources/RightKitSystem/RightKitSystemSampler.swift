#if os(macOS)
import Foundation

/// One pass over the sensors, reading the slow ones no more often than they change.
public struct RightKitSystemSampler {
    public struct Reading {
        public var network: RightKitNetworkThroughput.Rate?
        public var battery: RightKitBattery.Reading?
        public var fans: [RightKitSMCFans.Fan]
        public var temperatures: [(name: String, celsius: Double)]
    }

    private var network: RightKitNetworkThroughput
    private let fanName: (Int) -> String
    private let report: RightKitSensorReport
    private var battery: (at: Date, value: RightKitBattery.Reading?)?
    private var temperatures: (at: Date, value: [(name: String, celsius: Double)])?
    private var smc: RightKitSMCFans?
    private var smcOpened = false

    public init(
        network: RightKitNetworkThroughput, fanName: @escaping (Int) -> String,
        report: @escaping RightKitSensorReport
    ) {
        self.network = network
        self.fanName = fanName
        self.report = report
    }

    /// Without `detail` only the network rate is read.
    public mutating func sample(now: Date = Date(), detail: Bool = true) -> Reading {
        guard detail else {
            return Reading(network: network.sample(now: now), battery: nil, fans: [], temperatures: [])
        }
        return Reading(
            network: network.sample(now: now),
            battery: batteryReading(now: now),
            fans: fanSpeeds(),
            temperatures: temperatureReadings(now: now))
    }

    private mutating func batteryReading(now: Date) -> RightKitBattery.Reading? {
        if let battery, now.timeIntervalSince(battery.at) < 30 { return battery.value }
        let value = RightKitBattery.read()
        battery = (now, value)
        return value
    }

    private mutating func temperatureReadings(now: Date) -> [(name: String, celsius: Double)] {
        if let temperatures, now.timeIntervalSince(temperatures.at) < 10 { return temperatures.value }
        let value = RightKitSystemSensors.temperatures(report: report)
        temperatures = (now, value)
        return value
    }

    private mutating func fanSpeeds() -> [RightKitSMCFans.Fan] {
        if !smcOpened {
            smcOpened = true
            smc = RightKitSMCFans(fanName: fanName, report: report)
        }
        return smc?.fans() ?? []
    }
}
#endif
