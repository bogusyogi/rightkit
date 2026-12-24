#if os(macOS)
import Darwin
import Foundation

/// The memory and CPU time of one process, read between two looks at its start time so the figures cannot
/// be those of a process that took over the pid.
public struct RightKitProcessSample: Equatable, Sendable {
    public struct StartTime: Equatable, Sendable {
        public let sec: UInt64
        public let usec: UInt64
    }

    public enum Failure: Error, Equatable, Sendable {
        case vanished
        case reused(before: StartTime, after: StartTime)
        /// The failed call and its error number, such as `proc_pidinfo_errno_1`.
        case unavailable(String)
    }

    public let start: StartTime
    public let physicalFootprint: UInt64
    public let residentSize: UInt64
    /// As the kernel gives it, like `systemTime`.
    public let userTime: UInt64
    public let systemTime: UInt64
    /// Known only for the calling process.
    public let machPorts: Int?

    public static func read(pid: pid_t) throws -> RightKitProcessSample {
        let before = try startTime(pid)
        let usage = try resourceUsage(pid)
        let after = try startTime(pid)
        guard before == after else { throw Failure.reused(before: before, after: after) }
        return RightKitProcessSample(
            start: before, physicalFootprint: usage.ri_phys_footprint, residentSize: usage.ri_resident_size,
            userTime: usage.ri_user_time, systemTime: usage.ri_system_time,
            machPorts: pid == getpid() ? ownMachPortCount() : nil)
    }

    private static func startTime(_ pid: pid_t) throws -> StartTime {
        var info = proc_bsdinfo()
        let size = Int32(MemoryLayout<proc_bsdinfo>.size)
        let got = proc_pidinfo(pid, PROC_PIDTBSDINFO, 0, &info, size)
        if got <= 0 {
            if errno == ESRCH { throw Failure.vanished }
            throw Failure.unavailable("proc_pidinfo_errno_\(errno)")
        }
        if got != size { throw Failure.unavailable("proc_pidinfo_short_read") }
        return StartTime(sec: info.pbi_start_tvsec, usec: info.pbi_start_tvusec)
    }

    private static func resourceUsage(_ pid: pid_t) throws -> rusage_info_v4 {
        var info = rusage_info_v4()
        let rc = withUnsafeMutablePointer(to: &info) { ptr in
            ptr.withMemoryRebound(to: rusage_info_t?.self, capacity: 1) { proc_pid_rusage(pid, RUSAGE_INFO_V4, $0) }
        }
        if rc != 0 {
            if errno == ESRCH { throw Failure.vanished }
            throw Failure.unavailable("proc_pid_rusage_errno_\(errno)")
        }
        return info
    }

    private static func ownMachPortCount() -> Int? {
        var names: mach_port_name_array_t? = nil
        var namesCount: mach_msg_type_number_t = 0
        var types: mach_port_type_array_t? = nil
        var typesCount: mach_msg_type_number_t = 0
        guard mach_port_names(mach_task_self_, &names, &namesCount, &types, &typesCount) == KERN_SUCCESS else { return nil }
        let count = Int(namesCount)
        if let names = names {
            _ = vm_deallocate(mach_task_self_, vm_address_t(UInt(bitPattern: names)), vm_size_t(count * MemoryLayout<mach_port_name_t>.stride))
        }
        if let types = types {
            _ = vm_deallocate(mach_task_self_, vm_address_t(UInt(bitPattern: types)), vm_size_t(Int(typesCount) * MemoryLayout<mach_port_type_t>.stride))
        }
        return count
    }
}
#endif
