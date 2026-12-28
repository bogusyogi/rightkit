import Foundation

#if os(macOS)
import Darwin
import IOKit
import IOKit.ps
import SystemConfiguration

public typealias RightKitSensorReport = (String, [String: Int]) -> Void

public enum RightKitBattery {
    public struct Reading {
        public let percent: Int
        public let charging: Bool
        public let cycles: Int?
        public let health: Double?
        public let celsius: Double?
        public let watts: Double?
        public let minutesRemaining: Int?
        public let toFull: Bool
    }

    public static func read() -> Reading? {
        guard let charge = powerSourceCharge() else { return nil }
        let registry = registryFigures()
        let minutes = charge.charging
            ? (registry.timeRemaining ?? registry.avgToFull)
            : (registry.timeRemaining ?? registry.avgToEmpty)
        return Reading(percent: charge.percent, charging: charge.charging,
                       cycles: registry.cycles, health: registry.health,
                       celsius: registry.celsius, watts: registry.watts,
                       minutesRemaining: minutes, toFull: charge.charging)
    }

    private static func powerSourceCharge() -> (percent: Int, charging: Bool)? {
        let info = IOPSCopyPowerSourcesInfo().takeRetainedValue()
        guard let sources = IOPSCopyPowerSourcesList(info)?.takeRetainedValue() as? [CFTypeRef] else {
            return nil
        }
        for source in sources {
            guard let description = IOPSGetPowerSourceDescription(info, source)?
                    .takeUnretainedValue() as? [String: Any],
                  description["Type"] as? String == "InternalBattery",
                  let current = (description["Current Capacity"] as? NSNumber)?.doubleValue,
                  let maximum = (description["Max Capacity"] as? NSNumber)?.doubleValue,
                  maximum > 0
            else { continue }
            let percent = min(max(Int((current / maximum * 100).rounded()), 0), 100)
            return (percent, description["Is Charging"] as? Bool ?? false)
        }
        return nil
    }

    private struct Registry {
        var cycles: Int?
        var health: Double?
        var celsius: Double?
        var watts: Double?
        var timeRemaining: Int?
        var avgToEmpty: Int?
        var avgToFull: Int?
    }

    private static func registryFigures() -> Registry {
        var figures = Registry()
        let service = IOServiceGetMatchingService(kIOMainPortDefault,
                                                  IOServiceMatching("AppleSmartBattery"))
        guard service != 0 else { return figures }
        defer { IOObjectRelease(service) }
        var properties: Unmanaged<CFMutableDictionary>?
        guard IORegistryEntryCreateCFProperties(service, &properties, kCFAllocatorDefault, 0)
                == KERN_SUCCESS,
              let dictionary = properties?.takeRetainedValue() as? [String: Any]
        else { return figures }
        figures.cycles = (dictionary["CycleCount"] as? NSNumber).map(\.intValue)
        let design = (dictionary["DesignCapacity"] as? NSNumber)?.doubleValue ?? 0
        let full = ((dictionary["AppleRawMaxCapacity"] ?? dictionary["NominalChargeCapacity"])
            as? NSNumber)?.doubleValue ?? 0
        figures.health = design > 0 && full > 0 ? min(full / design, 1) : nil

        if let raw = (dictionary["Temperature"] as? NSNumber)?.doubleValue {
            let celsius = raw / 100
            figures.celsius = celsius > 0 && celsius < 100 ? celsius : nil
        }

        let amperage = ((dictionary["InstantAmperage"] as? NSNumber)
            ?? (dictionary["Amperage"] as? NSNumber))?.int64Value
        let millivolts = (dictionary["Voltage"] as? NSNumber)?.doubleValue ?? 0
        if let amperage, millivolts > 0 {
            let watts = Double(amperage) * millivolts / 1_000_000
            figures.watts = abs(watts) <= 300 ? watts : nil
        }

        func minutes(_ key: String) -> Int? {
            guard let value = (dictionary[key] as? NSNumber)?.intValue,
                  value > 0, value < 65535
            else { return nil }
            return value
        }
        figures.timeRemaining = minutes("TimeRemaining")
        figures.avgToEmpty = minutes("AvgTimeToEmpty")
        figures.avgToFull = minutes("AvgTimeToFull")
        return figures
    }
}

public struct RightKitNetworkThroughput {
    public struct Rate {
        public let interface: String
        public let kind: String
        public let down: Double
        public let up: Double
    }

    private struct Counters {
        let received: UInt32
        let sent: UInt32
    }

    private struct Last {
        let name: String
        let at: Date
        let counters: Counters
    }

    private let store: SCDynamicStore?
    private let wifiLabel: String
    private let ethernetLabel: String
    private var last: Last?
    private var kinds: [String: String] = [:]

    public init(storeName: String, wifiLabel: String, ethernetLabel: String) {
        store = SCDynamicStoreCreate(nil, storeName as CFString, nil, nil)
        self.wifiLabel = wifiLabel
        self.ethernetLabel = ethernetLabel
    }

    public mutating func sample(now: Date) -> Rate? {
        guard let name = primaryInterface(), let counters = Self.counters(for: name) else {
            last = nil
            return nil
        }
        let previous = last
        last = Last(name: name, at: now, counters: counters)
        guard let previous, previous.name == name else { return nil }
        let elapsed = now.timeIntervalSince(previous.at)
        guard elapsed > 0 else { return nil }
        let received = counters.received &- previous.counters.received
        let sent = counters.sent &- previous.counters.sent
        guard received < 0x8000_0000, sent < 0x8000_0000 else { return nil }
        return Rate(interface: name, kind: kind(for: name),
                    down: Double(received) / elapsed, up: Double(sent) / elapsed)
    }

    private func primaryInterface() -> String? {
        guard let store,
              let global = SCDynamicStoreCopyValue(store, "State:/Network/Global/IPv4" as CFString)
                as? [String: Any]
        else { return nil }
        return global["PrimaryInterface"] as? String
    }

    private mutating func kind(for name: String) -> String {
        if kinds[name] == nil {
            kinds = interfaceKinds()
            if kinds[name] == nil { kinds[name] = name }
        }
        return kinds[name] ?? name
    }

    private func interfaceKinds() -> [String: String] {
        guard let all = SCNetworkInterfaceCopyAll() as? [SCNetworkInterface] else { return [:] }
        var map: [String: String] = [:]
        for interface in all {
            guard let bsd = SCNetworkInterfaceGetBSDName(interface) as String?,
                  let type = SCNetworkInterfaceGetInterfaceType(interface) as String?
            else { continue }
            if type == kSCNetworkInterfaceTypeIEEE80211 as String {
                map[bsd] = wifiLabel
            } else if type == kSCNetworkInterfaceTypeEthernet as String {
                map[bsd] = ethernetLabel
            }
        }
        return map
    }

    private static func counters(for name: String) -> Counters? {
        var head: UnsafeMutablePointer<ifaddrs>?
        guard getifaddrs(&head) == 0, let first = head else { return nil }
        defer { freeifaddrs(head) }
        var cursor: UnsafeMutablePointer<ifaddrs>? = first
        while let entry = cursor?.pointee {
            if let address = entry.ifa_addr, Int32(address.pointee.sa_family) == AF_LINK,
               let data = entry.ifa_data, String(cString: entry.ifa_name) == name {
                let stats = data.assumingMemoryBound(to: if_data.self).pointee
                return Counters(received: stats.ifi_ibytes, sent: stats.ifi_obytes)
            }
            cursor = entry.ifa_next
        }
        return nil
    }
}

public final class RightKitSMCFans {
    public struct Fan {
        public let name: String
        public let rpm: Double
    }

    private static let recordSize = 80
    private static let keyNotFound: UInt8 = 0x84
    private static let selectorRead: UInt32 = 5
    private static let commandKeyInfo: UInt8 = 9
    private static let commandRead: UInt8 = 5

    private static let keyOffset = 0
    private static let dataSizeOffset = 28
    private static let dataTypeOffset = 32
    private static let resultOffset = 40
    private static let command8Offset = 42
    private static let bytesOffset = 48

    private var connection: io_connect_t = 0
    private let fanName: (Int) -> String
    private let report: RightKitSensorReport

    public init?(fanName: @escaping (Int) -> String, report: @escaping RightKitSensorReport) {
        self.fanName = fanName
        self.report = report
        let service = IOServiceGetMatchingService(kIOMainPortDefault, IOServiceMatching("AppleSMC"))
        guard service != 0 else {
            report("smc_fans.missing", [:])
            return nil
        }
        defer { IOObjectRelease(service) }
        let status = IOServiceOpen(service, mach_task_self_, 0, &connection)
        guard status == KERN_SUCCESS else {
            report("smc_fans.open_refused", ["status": Int(status)])
            return nil
        }
    }

    deinit {
        if connection != 0 { IOServiceClose(connection) }
    }

    public func fans() -> [Fan] {
        guard let count = read("FNum"), let first = count.bytes.first, first > 0 else { return [] }
        let fans = (0..<Int(min(first, 8))).compactMap { index -> Fan? in
            guard let value = read("F\(index)Ac"), let rpm = Self.speed(value),
                  rpm >= 0, rpm < 20_000 else { return nil }
            return Fan(name: fanName(index + 1), rpm: rpm)
        }
        if fans.isEmpty { report("smc_fans.unreadable", ["fans": Int(first)]) }
        return fans
    }

    private struct Value {
        let type: String
        let bytes: [UInt8]
    }

    private func read(_ key: String) -> Value? {
        guard let code = Self.fourCC(key) else { return nil }
        var request = [UInt8](repeating: 0, count: Self.recordSize)
        Self.store(code, at: Self.keyOffset, in: &request)
        request[Self.command8Offset] = Self.commandKeyInfo
        guard let info = answer(request) else { return nil }
        let size = Int(Self.load(info, at: Self.dataSizeOffset))
        let type = Self.load(info, at: Self.dataTypeOffset)
        guard size > 0, size <= 32 else { return nil }

        var fetch = [UInt8](repeating: 0, count: Self.recordSize)
        Self.store(code, at: Self.keyOffset, in: &fetch)
        Self.store(UInt32(size), at: Self.dataSizeOffset, in: &fetch)
        fetch[Self.command8Offset] = Self.commandRead
        guard let output = answer(fetch) else { return nil }
        let typeName = Self.string(type)
        return Value(type: typeName,
                     bytes: Array(output[Self.bytesOffset..<(Self.bytesOffset + size)]))
    }

    private func answer(_ input: [UInt8]) -> [UInt8]? {
        guard let output = call(input) else { return nil }
        let result = output[Self.resultOffset]
        if result != 0, result != Self.keyNotFound {
            report("smc_fans.read_refused", ["result": Int(result)])
        }
        return result == 0 ? output : nil
    }

    private func call(_ input: [UInt8]) -> [UInt8]? {
        var inputCopy = input
        var output = [UInt8](repeating: 0, count: Self.recordSize)
        var outputSize = Self.recordSize
        let status = inputCopy.withUnsafeMutableBytes { inBuffer in
            output.withUnsafeMutableBytes { outBuffer in
                IOConnectCallStructMethod(connection, Self.selectorRead,
                                          inBuffer.baseAddress, Self.recordSize,
                                          outBuffer.baseAddress, &outputSize)
            }
        }
        guard status == KERN_SUCCESS else {
            report("smc_fans.call_refused", ["status": Int(status)])
            return nil
        }
        return output
    }

    private static func speed(_ value: Value) -> Double? {
        switch value.type {
        case "flt ":
            guard value.bytes.count >= 4 else { return nil }
            let bits = value.bytes.prefix(4).enumerated().reduce(UInt32(0)) { sum, pair in
                sum | (UInt32(pair.element) << (8 * UInt32(pair.offset)))
            }
            return Double(Float(bitPattern: bits))
        case "fpe2":
            guard value.bytes.count >= 2 else { return nil }
            return Double(Int(value.bytes[0]) << 8 | Int(value.bytes[1])) / 4
        default:
            return nil
        }
    }

    private static func fourCC(_ key: String) -> UInt32? {
        let bytes = Array(key.utf8)
        guard bytes.count == 4 else { return nil }
        return bytes.reduce(UInt32(0)) { ($0 << 8) | UInt32($1) }
    }

    private static func string(_ code: UInt32) -> String {
        let bytes = [UInt8(code >> 24), UInt8((code >> 16) & 0xff), UInt8((code >> 8) & 0xff), UInt8(code & 0xff)]
        return String(bytes: bytes, encoding: .ascii) ?? ""
    }

    private static func store(_ value: UInt32, at offset: Int, in buffer: inout [UInt8]) {
        for index in 0..<4 {
            buffer[offset + index] = UInt8((value >> (8 * UInt32(index))) & 0xff)
        }
    }

    private static func load(_ buffer: [UInt8], at offset: Int) -> UInt32 {
        (0..<4).reduce(UInt32(0)) { sum, index in
            sum | (UInt32(buffer[offset + index]) << (8 * UInt32(index)))
        }
    }
}

public enum RightKitSystemSensors {
    public static func gpuUtilization() -> Double? {
        guard let matching = IOServiceMatching("IOAccelerator") else { return nil }
        var iterator: io_iterator_t = 0
        guard IOServiceGetMatchingServices(kIOMainPortDefault, matching, &iterator) == KERN_SUCCESS
        else { return nil }
        defer { IOObjectRelease(iterator) }
        var best: Double?
        var service = IOIteratorNext(iterator)
        while service != 0 {
            if let stats = IORegistryEntryCreateCFProperty(
                service, "PerformanceStatistics" as CFString, kCFAllocatorDefault, 0)?
                .takeRetainedValue() as? [String: Any],
                let value = (stats["Device Utilization %"] as? NSNumber)?.doubleValue {
                best = max(best ?? 0, min(max(value / 100, 0), 1))
            }
            IOObjectRelease(service)
            service = IOIteratorNext(iterator)
        }
        return best
    }

    public static func cpuTemperature(report: RightKitSensorReport) -> Double? {
        let values = HIDThermal.shared.temperatures(named: isDieSensor, report: report).map(\.celsius)
        guard !values.isEmpty else { return nil }
        return values.reduce(0, +) / Double(values.count)
    }

    public static func temperatures(report: RightKitSensorReport) -> [(name: String, celsius: Double)] {
        let readings = HIDThermal.shared.temperatures(named: { _ in true }, report: report)
        if readings.isEmpty { report("hid_thermal.no_readings", [:]) }
        return readings
    }

    private static func isDieSensor(_ name: String) -> Bool {
        let lower = name.lowercased()
        return lower.contains("tdie") || lower.contains("soc mtr")
    }
}

/// The private IOHID calls, looked up at run time: a macOS without one of them has no thermal readings,
/// and the app still starts.
private struct HIDSymbols {
    typealias Create = @convention(c) (CFAllocator?) -> Unmanaged<AnyObject>?
    typealias SetMatching = @convention(c) (AnyObject, CFDictionary) -> Int32
    typealias CopyServices = @convention(c) (AnyObject) -> Unmanaged<CFArray>?
    typealias CopyProperty = @convention(c) (AnyObject, CFString) -> Unmanaged<CFTypeRef>?
    typealias CopyEvent = @convention(c) (AnyObject, Int64, Int32, Int64) -> Unmanaged<AnyObject>?
    typealias GetFloatValue = @convention(c) (AnyObject, Int32) -> Double

    let create: Create
    let setMatching: SetMatching
    let copyServices: CopyServices
    let copyProperty: CopyProperty
    let copyEvent: CopyEvent
    let floatValue: GetFloatValue

    /// nil when any is missing; `missing` hears the name of each one that is.
    init?(missing: (String) -> Void) {
        let handle = dlopen(nil, RTLD_NOW)
        func find<Function>(_ name: String, as _: Function.Type) -> Function? {
            guard let handle, let symbol = dlsym(handle, name) else {
                missing(name)
                return nil
            }
            return unsafeBitCast(symbol, to: Function.self)
        }
        let create = find("IOHIDEventSystemClientCreate", as: Create.self)
        let setMatching = find("IOHIDEventSystemClientSetMatching", as: SetMatching.self)
        let copyServices = find("IOHIDEventSystemClientCopyServices", as: CopyServices.self)
        let copyProperty = find("IOHIDServiceClientCopyProperty", as: CopyProperty.self)
        let copyEvent = find("IOHIDServiceClientCopyEvent", as: CopyEvent.self)
        let floatValue = find("IOHIDEventGetFloatValue", as: GetFloatValue.self)
        guard let create, let setMatching, let copyServices, let copyProperty, let copyEvent, let floatValue
        else { return nil }
        self.create = create
        self.setMatching = setMatching
        self.copyServices = copyServices
        self.copyProperty = copyProperty
        self.copyEvent = copyEvent
        self.floatValue = floatValue
    }
}

private final class HIDThermal: @unchecked Sendable {
    static let shared = HIDThermal()

    private static let temperatureType: Int64 = 15
    private var sensors: [(name: String, service: AnyObject)]?
    private var client: AnyObject?
    private var symbols: HIDSymbols?

    private func load(report: RightKitSensorReport) -> [(name: String, service: AnyObject)] {
        if let sensors { return sensors }
        var found: [(name: String, service: AnyObject)] = []
        symbols = HIDSymbols { report("hid_thermal.unavailable", [$0: 1]) }
        guard let symbols else {
            sensors = found
            return found
        }
        if let created = symbols.create(kCFAllocatorDefault) {
            let client = created.takeRetainedValue()
            self.client = client
            let matching: [String: Any] = ["PrimaryUsagePage": 0xff00, "PrimaryUsage": 5]
            _ = symbols.setMatching(client, matching as CFDictionary)
            if let list = symbols.copyServices(client)?.takeRetainedValue() as? [AnyObject] {
                found = list.compactMap { service in
                    guard let name = symbols.copyProperty(service, "Product" as CFString)?
                        .takeRetainedValue() as? String else { return nil }
                    return (name, service)
                }
            }
            if found.isEmpty { report("hid_thermal.no_services", [:]) }
        } else {
            report("hid_thermal.no_client", [:])
        }
        sensors = found
        return found
    }

    func temperatures(named include: (String) -> Bool,
                      report: RightKitSensorReport) -> [(name: String, celsius: Double)] {
        let loaded = load(report: report)
        guard let symbols else { return [] }
        return loaded.compactMap { sensor in
            guard include(sensor.name),
                  let event = symbols.copyEvent(sensor.service, Self.temperatureType, 0, 0)?
                    .takeRetainedValue() else { return nil }
            let value = symbols.floatValue(event, Int32(Self.temperatureType << 16))
            guard value > 0, value < 150 else { return nil }
            return (sensor.name, value)
        }
    }
}
#endif
