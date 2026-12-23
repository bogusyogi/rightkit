#if os(macOS)
import AppKit
import Darwin
import Foundation

public enum RightKitSessionFocus {
    @discardableResult
    public static func focus(pid: pid_t, report: @escaping @Sendable (String) -> Void) async -> Bool {
        let app = owningApp(of: pid)
        let tty = tty(of: pid)
        let cwd = currentDirectory(of: pid)
        await Task.detached(priority: .userInitiated) {
            _ = RightKitTerminalTabFocus.selectTab(bundleID: app?.bundleIdentifier, pid: pid, tty: tty,
                                                   cwd: cwd, report: report)
        }.value
        guard let app else {
            report("no owning app for pid \(pid)")
            return false
        }
        return await MainActor.run { app.activate() }
    }

    public static func tty(of pid: pid_t) -> String? {
        var info = kinfo_proc()
        var size = MemoryLayout<kinfo_proc>.stride
        var mib: [Int32] = [CTL_KERN, KERN_PROC, KERN_PROC_PID, pid]
        guard sysctl(&mib, u_int(mib.count), &info, &size, nil, 0) == 0, size > 0
        else { return nil }
        guard info.kp_eproc.e_tdev != -1,
              let name = devname(info.kp_eproc.e_tdev, S_IFCHR)
        else { return nil }
        return String(cString: name)
    }

    public static func currentDirectory(of pid: pid_t) -> String? {
        var info = proc_vnodepathinfo()
        let read = proc_pidinfo(pid, PROC_PIDVNODEPATHINFO, 0, &info,
                                Int32(MemoryLayout<proc_vnodepathinfo>.size))
        guard read == Int32(MemoryLayout<proc_vnodepathinfo>.size) else { return nil }
        return withUnsafePointer(to: &info.pvi_cdir.vip_path) { pointer in
            pointer.withMemoryRebound(to: CChar.self, capacity: Int(MAXPATHLEN)) {
                String(cString: $0)
            }
        }
    }

    @discardableResult
    public static func activateApp(owning pid: pid_t, report: (String) -> Void) -> Bool {
        guard let app = owningApp(of: pid) else {
            report("no owning app for pid \(pid)")
            return false
        }
        return app.activate()
    }

    public static func owningApp(of pid: pid_t) -> NSRunningApplication? {
        for candidate in ancestry(of: pid) {
            if let app = NSRunningApplication(processIdentifier: candidate),
               app.bundleIdentifier != nil {
                return app
            }
        }
        return nil
    }

    public static func ancestry(of pid: pid_t, limit: Int = 8) -> [pid_t] {
        var chain: [pid_t] = []
        var current = pid
        while chain.count < limit, current > 1 {
            chain.append(current)
            guard let parent = parent(of: current), parent != current else { break }
            current = parent
        }
        return chain
    }

    public static func parent(of pid: pid_t) -> pid_t? {
        var info = kinfo_proc()
        var size = MemoryLayout<kinfo_proc>.stride
        var mib: [Int32] = [CTL_KERN, KERN_PROC, KERN_PROC_PID, pid]
        guard sysctl(&mib, u_int(mib.count), &info, &size, nil, 0) == 0, size > 0
        else { return nil }
        return info.kp_eproc.e_ppid
    }
}
#endif
