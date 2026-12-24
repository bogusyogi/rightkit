#if os(macOS)
import Darwin
import Foundation

/// Kernel counters for CPU, memory and swap.
public enum RightKitHostStats {
    public struct CPUTicks: Sendable {
        public let busy: UInt32
        public let idle: UInt32

        public init(busy: UInt32, idle: UInt32) {
            self.busy = busy
            self.idle = idle
        }

        /// Share of the time between `base` and these ticks that was busy; nil with no change.
        public func busyFraction(since base: CPUTicks) -> Double? {
            let busy = Double(self.busy &- base.busy)
            let total = busy + Double(idle &- base.idle)
            return total > 0 ? busy / total : nil
        }
    }

    /// The busy share between one reading and the next; the first counts from boot.
    public struct CPUMeter: Sendable {
        public enum Reading: Equatable, Sendable {
            /// The kernel gave no counters.
            case unavailable
            /// No time passed since the last reading.
            case unchanged
            case busy(Double)
        }

        private var previous = CPUTicks(busy: 0, idle: 0)

        public init() {}

        public mutating func sample(_ now: CPUTicks? = RightKitHostStats.cpuTicks()) -> Reading {
            guard let now else { return .unavailable }
            let base = previous
            previous = now
            guard let busy = now.busyFraction(since: base) else { return .unchanged }
            return .busy(min(max(busy, 0), 1))
        }
    }

    public enum Pressure: Sendable {
        case normal, warning, critical, unknown
    }

    private static let host = mach_host_self()

    public static func cpuTicks() -> CPUTicks? {
        var info = host_cpu_load_info_data_t()
        var count = mach_msg_type_number_t(
            MemoryLayout<host_cpu_load_info_data_t>.stride / MemoryLayout<integer_t>.stride)
        let result = withUnsafeMutablePointer(to: &info) {
            $0.withMemoryRebound(to: integer_t.self, capacity: Int(count)) {
                host_statistics(host, HOST_CPU_LOAD_INFO, $0, &count)
            }
        }
        guard result == KERN_SUCCESS else { return nil }
        let ticks = info.cpu_ticks
        return CPUTicks(busy: ticks.0 &+ ticks.1 &+ ticks.3, idle: ticks.2)
    }

    /// App, wired and compressed memory.
    public static func usedMemoryBytes() -> Int64? {
        var stats = vm_statistics64_data_t()
        var count = mach_msg_type_number_t(
            MemoryLayout<vm_statistics64_data_t>.stride / MemoryLayout<integer_t>.stride)
        let result = withUnsafeMutablePointer(to: &stats) {
            $0.withMemoryRebound(to: integer_t.self, capacity: Int(count)) {
                host_statistics64(host, HOST_VM_INFO64, $0, &count)
            }
        }
        guard result == KERN_SUCCESS else { return nil }
        var pageSize: vm_size_t = 0
        guard host_page_size(host, &pageSize) == KERN_SUCCESS else { return nil }
        let page = Int64(pageSize)
        let app = Int64(stats.internal_page_count) - Int64(stats.purgeable_count)
        let pages = max(app, 0) + Int64(stats.wire_count) + Int64(stats.compressor_page_count)
        return pages * page
    }

    /// Memory in use as a share of the whole, from the kernel's free level when it gives one.
    public static func memoryFraction(used: Int64?) -> Double? {
        if let level = sysctl("kern.memorystatus_level") { return unitFraction(1 - Double(level) / 100) }
        let total = Int64(ProcessInfo.processInfo.physicalMemory)
        guard let used, total > 0 else { return nil }
        return unitFraction(Double(used) / Double(total))
    }

    static func unitFraction(_ value: Double) -> Double { min(max(value, 0), 1) }

    public static func memoryPressure() -> Pressure {
        switch sysctl("kern.memorystatus_vm_pressure_level") {
        case 1: return .normal
        case 2: return .warning
        case 4: return .critical
        default: return .unknown
        }
    }

    public static func swap() -> (used: Int64, total: Int64)? {
        var usage = xsw_usage()
        var size = MemoryLayout<xsw_usage>.size
        guard sysctlbyname("vm.swapusage", &usage, &size, nil, 0) == 0 else { return nil }
        return (Int64(usage.xsu_used), Int64(usage.xsu_total))
    }

    private static func sysctl(_ name: String) -> Int32? {
        var value: Int32 = 0
        var size = MemoryLayout<Int32>.size
        guard sysctlbyname(name, &value, &size, nil, 0) == 0 else { return nil }
        return value
    }
}
#endif
