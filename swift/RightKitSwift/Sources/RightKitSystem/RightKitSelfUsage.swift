#if os(macOS)
import Darwin
import Foundation

/// The processor time and memory of this process, one figure every ten minutes.
public struct RightKitSelfUsageMeter {
    public enum Reading: Equatable, Sendable {
        case unreadable
        case used(cpuPermille: Int, residentMegabytes: Int)
    }

    private let interval: TimeInterval = 600
    private var last: (at: Date, cpuSeconds: Double)?

    public init() {}

    /// Nil before the interval is over and on the first reading, which has nothing to compare with.
    public mutating func read(at now: Date) -> Reading? {
        if let last, now.timeIntervalSince(last.at) < interval { return nil }
        var times = rusage()
        var memory = rusage_info_v4()
        let memoryRead = withUnsafeMutablePointer(to: &memory) { pointer in
            pointer.withMemoryRebound(to: rusage_info_t?.self, capacity: 1) {
                proc_pid_rusage(getpid(), RUSAGE_INFO_V4, $0)
            }
        }
        guard getrusage(RUSAGE_SELF, &times) == 0, memoryRead == 0 else {
            last = (now, .nan)
            return .unreadable
        }
        let cpu = Double(times.ru_utime.tv_sec + times.ru_stime.tv_sec)
            + Double(times.ru_utime.tv_usec + times.ru_stime.tv_usec) / 1_000_000
        let before = last
        last = (now, cpu)
        guard let before, before.cpuSeconds.isFinite else { return nil }
        let permille = (cpu - before.cpuSeconds) / now.timeIntervalSince(before.at) * 1000
        return .used(cpuPermille: Int(permille.rounded()), residentMegabytes: Int(memory.ri_resident_size / 1_048_576))
    }
}
#endif
