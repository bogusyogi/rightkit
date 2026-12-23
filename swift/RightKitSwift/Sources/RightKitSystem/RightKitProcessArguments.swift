#if os(macOS)
import Darwin
import Foundation

extension RightKitProcesses {
    /// The first argument after the program name, or nil when it cannot be read.
    public static func firstArgument(of pid: pid_t) -> String? {
        var mib: [Int32] = [CTL_KERN, KERN_PROCARGS2, pid]
        var size = 0
        guard sysctl(&mib, 3, nil, &size, nil, 0) == 0, size > MemoryLayout<Int32>.size else { return nil }
        var data = [UInt8](repeating: 0, count: size)
        guard sysctl(&mib, 3, &data, &size, nil, 0) == 0 else { return nil }
        var index = MemoryLayout<Int32>.size
        func skipString() { while index < size, data[index] != 0 { index += 1 } }
        func skipNulls() { while index < size, data[index] == 0 { index += 1 } }
        skipString(); skipNulls()
        skipString(); skipNulls()
        let begin = index
        skipString()
        return begin < index ? String(decoding: data[begin..<index], as: UTF8.self) : nil
    }
}
#endif
