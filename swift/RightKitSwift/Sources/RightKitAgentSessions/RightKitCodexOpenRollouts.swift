#if os(macOS)
import Darwin
import Foundation

public enum RightKitCodexOpenRollouts {
    public static func paths(under root: URL, pids suppliedPIDs: [pid_t]? = nil) -> Set<String> {
        let pids: [pid_t]
        if let suppliedPIDs {
            pids = suppliedPIDs
        } else {
            var count = proc_listpids(UInt32(PROC_ALL_PIDS), 0, nil, 0)
            guard count > 0 else { return [] }
            var listed = [pid_t](repeating: 0,
                                 count: Int(count) / MemoryLayout<pid_t>.stride + 16)
            count = proc_listpids(UInt32(PROC_ALL_PIDS), 0, &listed,
                                  Int32(listed.count * MemoryLayout<pid_t>.stride))
            guard count > 0 else { return [] }
            pids = listed.prefix(Int(count) / MemoryLayout<pid_t>.stride).filter(isCodex)
        }

        let prefix = root.path.hasSuffix("/") ? root.path : root.path + "/"
        var resolvedPrefix = prefix
        if let resolved = realpath(root.path, nil) {
            let path = String(cString: resolved)
            free(resolved)
            resolvedPrefix = path.hasSuffix("/") ? path : path + "/"
        }
        var found: Set<String> = []
        for pid in pids where pid > 0 {
            let size = proc_pidinfo(pid, PROC_PIDLISTFDS, 0, nil, 0)
            guard size > 0 else { continue }
            var fds = [proc_fdinfo](repeating: proc_fdinfo(),
                                    count: Int(size) / MemoryLayout<proc_fdinfo>.stride + 8)
            let read = proc_pidinfo(pid, PROC_PIDLISTFDS, 0, &fds,
                                    Int32(fds.count * MemoryLayout<proc_fdinfo>.stride))
            guard read > 0 else { continue }
            for fd in fds.prefix(Int(read) / MemoryLayout<proc_fdinfo>.stride)
                where fd.proc_fdtype == UInt32(PROX_FDTYPE_VNODE) {
                var info = vnode_fdinfowithpath()
                let infoSize = Int32(MemoryLayout<vnode_fdinfowithpath>.size)
                guard proc_pidfdinfo(pid, fd.proc_fd, PROC_PIDFDVNODEPATHINFO,
                                     &info, infoSize) == infoSize else { continue }
                let path = withUnsafePointer(to: &info.pvip.vip_path) {
                    $0.withMemoryRebound(to: CChar.self, capacity: Int(MAXPATHLEN)) {
                        String(cString: $0)
                    }
                }
                guard path.hasSuffix(".jsonl") else { continue }
                if path.hasPrefix(prefix) {
                    found.insert(path)
                } else if path.hasPrefix(resolvedPrefix) {
                    found.insert(prefix + path.dropFirst(resolvedPrefix.count))
                }
            }
        }
        return found
    }

    private static func isCodex(_ pid: pid_t) -> Bool {
        var info = proc_bsdinfo()
        guard proc_pidinfo(pid, PROC_PIDTBSDINFO, 0, &info,
                           Int32(MemoryLayout<proc_bsdinfo>.size))
                == Int32(MemoryLayout<proc_bsdinfo>.size)
        else { return false }
        return withUnsafePointer(to: &info.pbi_comm) {
            $0.withMemoryRebound(to: CChar.self, capacity: Int(MAXCOMLEN)) {
                String(cString: $0) == "codex"
            }
        }
    }
}
#endif
