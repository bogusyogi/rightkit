#if os(macOS)
import Darwin
import Foundation

public enum RightKitTrashMoveOutcome: Equatable, Sendable {
    /// Moved to `target`; `unownedEntries` could not be handed to the user.
    case moved(target: String, unownedEntries: Int)
    case failed(code: Int, reason: String)
    case noFreeName
}

/// The file operations of a root helper's move to Trash. The caller applies ``RightKitTrashPolicy``
/// first and checks that the requesting process belongs to the user it names.
public enum RightKitTrashMover {
    /// The user's Trash, created when absent. nil for a system account, a home outside `/Users`, or a
    /// `.Trash` that is not a folder the user owns.
    public static func trashDirectory(forUser uid: uid_t) -> (path: String, gid: gid_t)? {
        guard uid >= 500, let pw = getpwuid(uid), let dir = pw.pointee.pw_dir else { return nil }
        let home = String(cString: dir)
        guard home.hasPrefix("/Users/"), !home.contains("..") else { return nil }
        let trash = home + "/.Trash"
        var info = stat()
        if lstat(trash, &info) != 0 {
            guard mkdir(trash, 0o700) == 0 else { return nil }
            chown(trash, uid, pw.pointee.pw_gid)
            return (trash, pw.pointee.pw_gid)
        }
        guard (info.st_mode & 0o170000) == 0o040000, info.st_uid == uid else { return nil }
        return (trash, pw.pointee.pw_gid)
    }

    /// Renames `path` into `trash` without replacing anything there, numbering the name if needed,
    /// then gives the moved tree to the user without following links.
    public static func move(_ path: String, toTrash trash: String, uid: uid_t, gid: gid_t) -> RightKitTrashMoveOutcome {
        let name = (path as NSString).lastPathComponent
        let stem = (name as NSString).deletingPathExtension
        let ext = (name as NSString).pathExtension
        for n in 1...1000 {
            let candidate = n == 1 ? name : (ext.isEmpty ? "\(stem) \(n)" : "\(stem) \(n).\(ext)")
            let target = trash + "/" + candidate
            if renamex_np(path, target, 0x4) == 0 {
                return .moved(target: target, unownedEntries: giveToUser(target, uid: uid, gid: gid))
            }
            if errno != EEXIST {
                let code = Int(errno)
                return .failed(code: code, reason: String(cString: strerror(errno)))
            }
        }
        return .noFreeName
    }

    private static func giveToUser(_ root: String, uid: uid_t, gid: gid_t) -> Int {
        var failures = 0
        guard let start = strdup(root) else { return 1 }
        defer { free(start) }
        var argv: [UnsafeMutablePointer<CChar>?] = [start, nil]
        guard let walk = fts_open(&argv, 0x10 | 0x04 | 0x40, nil) else { return 1 }
        defer { fts_close(walk) }
        while let entry = fts_read(walk) {
            switch Int32(entry.pointee.fts_info) {
            case 6: continue
            case 4, 7, 10: failures += 1; continue
            default: break
            }
            if lchown(entry.pointee.fts_path, uid, gid) != 0 { failures += 1 }
        }
        return failures
    }
}
#endif
