#if os(macOS)
import Darwin
import Foundation

public enum RightKitTrashMoveOutcome: Equatable, Sendable {
    /// Moved to `target`; `unownedEntries` could not be handed to the user.
    case moved(target: String, unownedEntries: Int)
    case failed(code: Int, reason: String)
    case noFreeName
}

/// The file operations of a root helper's move to Trash. The caller checks that the requesting process
/// belongs to an administrator and to the user it names.
///
/// The user controls folders these operations pass through, so nothing is renamed or given away by a
/// full path: folders are opened refusing any link on the way, and ownership changes only through an
/// open file descriptor.
public enum RightKitTrashMover {
    /// Opens a folder only to name things in it, with no link anywhere in its path.
    private static let searchOnly: Int32 = O_EXEC | O_DIRECTORY | O_NOFOLLOW_ANY
    /// Opens an entry to hand it over: a link opens as itself and nothing blocks.
    private static let asItself: Int32 = O_RDONLY | O_SYMLINK | O_NONBLOCK | O_NOCTTY
    /// Each level of the walk holds a descriptor open.
    private static let maxDepth = 128

    /// The user's Trash, created when absent. nil for a system account, a home outside `/Users`, or a
    /// `.Trash` that is not a folder the user owns.
    public static func trashDirectory(forUser uid: uid_t) -> (path: String, gid: gid_t)? {
        guard uid >= 500, let pw = getpwuid(uid), let dir = pw.pointee.pw_dir else { return nil }
        let home = String(cString: dir)
        let gid = pw.pointee.pw_gid
        guard home.hasPrefix("/Users/"), !home.contains(".."), prepareTrash(inHome: home, uid: uid, gid: gid)
        else { return nil }
        return (home + "/.Trash", gid)
    }

    /// Makes `.Trash` in `home` when absent. true when it is then a folder `uid` owns.
    static func prepareTrash(inHome home: String, uid: uid_t, gid: gid_t) -> Bool {
        let parent = open(home, searchOnly)
        guard parent >= 0 else { return false }
        defer { close(parent) }
        if mkdirat(parent, ".Trash", 0o700) == 0 {
            let made = openat(parent, ".Trash", searchOnly)
            guard made >= 0 else { return false }
            defer { close(made) }
            guard fchown(made, uid, gid) == 0 else { return false }
        } else if errno != EEXIST {
            return false
        }
        var info = stat()
        return fstatat(parent, ".Trash", &info, AT_SYMLINK_NOFOLLOW) == 0
            && info.st_mode & S_IFMT == S_IFDIR && info.st_uid == uid
    }

    /// Renames `path` into `trash` without replacing anything there, numbering the name if needed,
    /// then gives the moved tree to the user. A link in either folder's path fails the move. A file
    /// with more than one hard link keeps its owner.
    ///
    /// `policy` is applied to the item under the folder that was opened, where that folder is now, so a
    /// folder swapped in after the caller looked at `path` is judged for itself. A refusal fails with
    /// `EPERM`.
    public static func move(
        _ path: String, toTrash trash: String, uid: uid_t, gid: gid_t,
        policy: RightKitTrashPolicy = RightKitTrashPolicy()
    ) -> RightKitTrashMoveOutcome {
        move(path, toTrash: trash, uid: uid, gid: gid, refusal: { opened in
            policy.refusal(for: opened).map { "policy: \($0)" }
        })
    }

    /// The same move, with `refusal` asked about the item's path under the opened folder.
    static func move(
        _ path: String, toTrash trash: String, uid: uid_t, gid: gid_t, refusal: (String) -> String?
    ) -> RightKitTrashMoveOutcome {
        let name = (path as NSString).lastPathComponent
        guard !["", "/", ".", ".."].contains(name) else { return failed(EINVAL) }
        let stem = (name as NSString).deletingPathExtension
        let ext = (name as NSString).pathExtension

        let from = open((path as NSString).deletingLastPathComponent, searchOnly)
        guard from >= 0 else { return failed(errno) }
        defer { close(from) }
        let into = open(trash, searchOnly)
        guard into >= 0 else { return failed(errno) }
        defer { close(into) }
        var folder = stat()
        guard fstat(into, &folder) == 0, folder.st_uid == uid else { return failed(EPERM) }

        // Opened before the rename and held across it: ownership goes to this very item.
        let item = openEntry(in: from, name)
        defer { if item >= 0 { close(item) } }

        guard let parent = currentPath(of: from) else { return failed(errno) }
        if let why = refusal((parent as NSString).appendingPathComponent(name)) {
            return .failed(code: Int(EPERM), reason: why)
        }

        for n in 1...1000 {
            let candidate = n == 1 ? name : (ext.isEmpty ? "\(stem) \(n)" : "\(stem) \(n).\(ext)")
            if renameatx_np(from, name, into, candidate, 0x4) == 0 {
                var held = stat()
                var arrived = stat()
                // Something swapped in between the open and the rename is left as it was.
                let same = item >= 0 && fstat(item, &held) == 0
                    && fstatat(into, candidate, &arrived, AT_SYMLINK_NOFOLLOW) == 0
                    && held.st_dev == arrived.st_dev && held.st_ino == arrived.st_ino
                return .moved(
                    target: trash + "/" + candidate,
                    unownedEntries: same ? give(item, uid: uid, gid: gid, volume: held.st_dev, depth: 0) : 1)
            }
            if errno != EEXIST { return failed(errno) }
        }
        return .noFreeName
    }

    private static func failed(_ code: Int32) -> RightKitTrashMoveOutcome {
        .failed(code: Int(code), reason: String(cString: strerror(code)))
    }

    /// Where the open `folder` is now, as the system names it. nil, with `errno` set, when it cannot say.
    private static func currentPath(of folder: Int32) -> String? {
        var buffer = [CChar](repeating: 0, count: Int(PATH_MAX))
        return buffer.withUnsafeMutableBytes { bytes in
            guard let start = bytes.baseAddress, fcntl(folder, F_GETPATH, start) == 0 else { return nil }
            return String(cString: start.assumingMemoryBound(to: CChar.self))
        }
    }

    /// Opens a file, folder or link in `folder` without following it. -1 for anything else.
    private static func openEntry(in folder: Int32, _ name: UnsafePointer<CChar>) -> Int32 {
        var info = stat()
        guard fstatat(folder, name, &info, AT_SYMLINK_NOFOLLOW) == 0,
              [S_IFREG, S_IFDIR, S_IFLNK].contains(info.st_mode & S_IFMT) else { return -1 }
        return openat(folder, name, asItself)
    }

    /// Gives the open `entry` and what is under it to the user; returns how many entries stayed as they
    /// were. A folder is handed over after its contents, so the user cannot change one still being walked.
    private static func give(_ entry: Int32, uid: uid_t, gid: gid_t, volume: dev_t, depth: Int) -> Int {
        var info = stat()
        guard fstat(entry, &info) == 0, info.st_dev == volume else { return 1 }
        var failures = 0
        if info.st_mode & S_IFMT == S_IFDIR {
            failures = giveContents(of: entry, uid: uid, gid: gid, volume: volume, depth: depth)
        } else if info.st_nlink > 1 {
            // Its other name may be a file the user could never have moved.
            return 1
        }
        return failures + (fchown(entry, uid, gid) == 0 ? 0 : 1)
    }

    private static func giveContents(of folder: Int32, uid: uid_t, gid: gid_t, volume: dev_t, depth: Int) -> Int {
        guard depth < maxDepth else { return 1 }
        let copy = dup(folder)
        guard copy >= 0 else { return 1 }
        guard let listing = fdopendir(copy) else {
            close(copy)
            return 1
        }
        defer { closedir(listing) }
        let nameOffset = MemoryLayout<dirent>.offset(of: \dirent.d_name)!
        var failures = 0
        while true {
            errno = 0
            guard let record = readdir(listing) else { break }
            // Pointed at in place: a record is shorter than `dirent`, so its name must not be copied out.
            let name = UnsafeRawPointer(record).advanced(by: nameOffset).assumingMemoryBound(to: CChar.self)
            if strcmp(name, ".") == 0 || strcmp(name, "..") == 0 { continue }
            let child = openEntry(in: folder, name)
            guard child >= 0 else {
                failures += 1
                continue
            }
            failures += give(child, uid: uid, gid: gid, volume: volume, depth: depth + 1)
            close(child)
        }
        return errno == 0 ? failures : failures + 1
    }
}
#endif
