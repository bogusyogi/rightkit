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
    private var battery = RightKitTimedValue<RightKitBattery.Reading?>()
    private var temperatures = RightKitTimedValue<[(name: String, celsius: Double)]>()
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
        let report = report
        return Reading(
            network: network.sample(now: now),
            battery: battery.value(lifetime: 30, now: now) { RightKitBattery.read() },
            fans: fanSpeeds(),
            temperatures: temperatures.value(lifetime: 10, now: now) { RightKitSystemSensors.temperatures(report: report) })
    }

    private mutating func fanSpeeds() -> [RightKitSMCFans.Fan] {
        if !smcOpened {
            smcOpened = true
            smc = RightKitSMCFans(fanName: fanName, report: report)
        }
        return smc?.fans() ?? []
    }
}

extension RightKitSystemSampler.Reading {
    /// The reading as a JSON object, with at most forty temperatures.
    public var published: [String: Any] {
        var state: [String: Any] = [:]
        if let network {
            let row: [String: Any] = ["interface": network.interface, "kind": network.kind,
                                      "down": network.down, "up": network.up]
            state["network"] = row
        }
        if let battery {
            var row: [String: Any] = ["percent": battery.percent, "charging": battery.charging]
            if let cycles = battery.cycles { row["cycles"] = cycles }
            if let health = battery.health { row["health"] = health }
            if let celsius = battery.celsius { row["celsius"] = celsius }
            if let watts = battery.watts { row["watts"] = watts }
            if let minutes = battery.minutesRemaining {
                row["minutes"] = minutes
                row["toFull"] = battery.toFull
            }
            state["battery"] = row
        }
        if !fans.isEmpty {
            let rows: [[String: Any]] = fans.map { ["name": $0.name, "rpm": $0.rpm] }
            state["fans"] = rows
        }
        if !temperatures.isEmpty {
            let rows: [[String: Any]] = temperatures.prefix(40).map { ["name": $0.name, "celsius": $0.celsius] }
            state["temperatures"] = rows
        }
        return state
    }
}

/// The newest published reading, kept for a reader on another thread.
public final class RightKitLatestReading: @unchecked Sendable {
    private let lock = NSLock()
    private var latest: [String: Any] = [:]

    public init() {}

    public func publish(_ state: [String: Any]) {
        lock.lock()
        latest = state
        lock.unlock()
    }

    public var current: [String: Any] {
        lock.lock()
        defer { lock.unlock() }
        return latest
    }
}

/// Whether anybody looks at the detailed readings: a hovering pointer or an open settings window.
public final class RightKitDetailDemand: @unchecked Sendable {
    private let lock = NSLock()
    private var hovering = false
    private var hubOpen = false

    public init() {}

    public var isWanted: Bool {
        lock.lock()
        defer { lock.unlock() }
        return hovering || hubOpen
    }

    public func set(hovering newHovering: Bool? = nil, hubOpen newHubOpen: Bool? = nil) {
        lock.lock()
        if let newHovering { hovering = newHovering }
        if let newHubOpen { hubOpen = newHubOpen }
        lock.unlock()
    }
}
#endif
