#if os(macOS)
import Darwin
import Foundation
import RightKitDB

private func openStore(_ url: URL) -> RightKitReadOnlyDB? {
    var options = RightKitDBOptions()
    options.immutableFallback = true
    return try? RightKitReadOnlyDB(path: url.path, options: options)
}

private extension RightKitReadOnlyDB {
    func textRows(_ sql: String) -> [[String]] {
        ((try? query(sql)) ?? []).map { row in
            row.map { value in
                switch value {
                case .null, .blob: ""
                case let .integer(v): String(v)
                case let .real(v): String(v)
                case let .text(v): v
                }
            }
        }
    }
}

public enum RightKitRightKitCodexThreadStore {
    public static func newestDesktopThread(in url: URL, fallbackTitle: String = "Codex")
    -> (title: String, updatedAt: Date, threadID: String)? {
        guard let db = openStore(url) else { return nil }

        let rows = db.textRows("""
            SELECT source_updated_at, display_title, thread_id
            FROM local_thread_catalog ORDER BY source_updated_at DESC LIMIT 1
            """)
        guard let row = rows.first, let seconds = Double(row[0]) else { return nil }
        let title = row[1].isEmpty ? fallbackTitle : row[1]
        return (title, Date(timeIntervalSince1970: seconds), row[2])
    }

    public static func newestRollout(in store: URL) -> URL? {
        guard let db = openStore(store) else { return nil }

        let paths = db.textRows(
            "SELECT rollout_path FROM threads WHERE archived = 0 ORDER BY updated_at_ms DESC LIMIT 8"
        ).map { $0[0] }
        return paths
            .filter { !$0.isEmpty }
            .map { URL(fileURLWithPath: ($0 as NSString).expandingTildeInPath) }
            .first { FileManager.default.fileExists(atPath: $0.path) }
    }

    public static func recentThreads(in store: URL, limit: Int = 24) -> [RightKitCodexThread] {
        guard let db = openStore(store) else { return [] }

        let present = Set(db.textRows("SELECT name FROM pragma_table_info('threads')").map { $0[0] })
        guard present.contains("rollout_path") else { return [] }
        func column(_ name: String) -> String { present.contains(name) ? name : "NULL" }

        let preview: String
        switch (present.contains("preview"), present.contains("title")) {
        case (true, true):  preview = "COALESCE(NULLIF(preview, ''), title)"
        case (true, false): preview = "preview"
        case (false, true): preview = "title"
        case (false, false): preview = "NULL"
        }
        let parent = present.contains("source") && present.contains("id")
            ? "CASE WHEN json_valid(source) THEN json_extract(source, '$.subagent.thread_spawn.parent_thread_id') END"
            : "NULL"
        let helper = present.contains("source")
            ? "CASE WHEN json_valid(source) THEN json_extract(source, '$.subagent') IS NOT NULL ELSE 0 END"
            : "0"
        let select = """
            SELECT \(column("id")), rollout_path, \(column("name")), \(preview), \
            \(column("cwd")), \(parent), \(helper) FROM threads
            """
        let active = present.contains("archived") ? "WHERE archived = 0" : ""
        let order = present.contains("updated_at_ms") ? "updated_at_ms" : "rowid"

        var threads = db.textRows("\(select) \(active) ORDER BY \(order) DESC LIMIT \(limit)")
            .map(RightKitCodexThread.init(row:))
            .map(\.withParentFromRollout)

        guard present.contains("id") else { return threads }
        var known = Set(threads.map(\.id))
        for _ in 0..<4 {
            let missing = Set(threads.compactMap(\.parentID))
                .subtracting(known)
                .filter(RightKitCodexThread.isPlainID)
            guard !missing.isEmpty else { break }
            let list = missing.sorted().map { "'\($0)'" }.joined(separator: ",")
            let found = db.textRows("\(select) WHERE id IN (\(list))")
                .map(RightKitCodexThread.init(row:))
                .map(\.withParentFromRollout)
            guard !found.isEmpty else { break }
            threads += found
            known.formUnion(found.map(\.id))
        }
        return threads
    }
}

public struct RightKitCodexThread: Equatable {
    public let id: String
    public let rollout: URL?
    public let name: String?
    public let preview: String?
    public let cwd: String?
    public let parentID: String?
    public let isHelper: Bool

    public var key: String { id.isEmpty ? (rollout?.path ?? "") : id }

    public var withParentFromRollout: RightKitCodexThread {
        guard isHelper, parentID == nil, let rollout,
              let parent = Self.parent(fromRolloutHead: rollout)
        else { return self }
        return RightKitCodexThread(id: id, rollout: rollout, name: name, preview: preview,
                           cwd: cwd, parentID: parent, isHelper: isHelper)
    }

    public static let longestHead = 512 * 1024

    public static func parent(fromRolloutHead url: URL) -> String? {
        guard let handle = try? FileHandle(forReadingFrom: url) else { return nil }
        defer { try? handle.close() }

        var head = Data()
        while head.count < longestHead {
            guard let chunk = try? handle.read(upToCount: 64 * 1024), !chunk.isEmpty else { break }
            if let newline = chunk.firstIndex(of: UInt8(ascii: "\n")) {
                head.append(chunk[chunk.startIndex..<newline])
                break
            }
            head.append(chunk)
        }
        guard let object = try? JSONSerialization.jsonObject(with: head) as? [String: Any],
              object["type"] as? String == "session_meta",
              let payload = object["payload"] as? [String: Any],
              let parent = payload["parent_thread_id"] as? String,
              isPlainID(parent)
        else { return nil }
        return parent
    }

    public func label(fallback: String) -> String {
        if let name { return name }
        if let line = preview.map(Self.request(in:)).flatMap(Self.firstLine) { return line }
        if let cwd {
            let folder = (cwd as NSString).lastPathComponent
            if !folder.isEmpty, folder != "/" { return folder }
        }
        return fallback
    }

    public static func request(in preview: String) -> String {
        var lines = decodingNumericReferences(preview)
            .split(whereSeparator: \.isNewline)
            .map(String.init)

        if let marker = lines.lastIndex(where: {
            $0.trimmingCharacters(in: .whitespaces).hasPrefix("## My request")
        }) {
            lines = Array(lines[(marker + 1)...])
        } else if let first = lines.firstIndex(where: {
                      !$0.trimmingCharacters(in: .whitespaces).isEmpty
                  }),
                  let tag = openingTag(lines[first]),
                  let close = lines[first...].firstIndex(where: {
                      $0.trimmingCharacters(in: .whitespaces).hasPrefix("</\(tag)")
                  }) {
            lines = Array(lines[(close + 1)...])
        }
        return lines.joined(separator: "\n")
    }

    private static func openingTag(_ line: String) -> String? {
        let trimmed = line.trimmingCharacters(in: .whitespaces)
        guard trimmed.hasPrefix("<"),
              let first = trimmed.dropFirst().first, first.isLetter
        else { return nil }
        let name = trimmed.dropFirst().prefix { $0.isLetter || $0.isNumber || $0 == "_" || $0 == "-" }
        return name.isEmpty ? nil : String(name)
    }

    private static func decodingNumericReferences(_ text: String) -> String {
        guard text.contains("&#") else { return text }
        var out = ""
        var rest = Substring(text)
        while let start = rest.range(of: "&#") {
            out += rest[..<start.lowerBound]
            let after = rest[start.upperBound...]
            let isHex = after.first == "x" || after.first == "X"
            let digits = (isHex ? after.dropFirst() : after).prefix { $0.isHexDigit }
            let end = digits.endIndex
            if !digits.isEmpty, end < rest.endIndex, rest[end] == ";",
               let value = UInt32(digits, radix: isHex ? 16 : 10),
               let scalar = Unicode.Scalar(value) {
                out.unicodeScalars.append(scalar)
                rest = rest[rest.index(after: end)...]
            } else {
                out += "&#"
                rest = after
            }
        }
        return out + rest
    }

    public static let longestPreview = 48

    public static func firstLine(_ text: String) -> String? {
        guard let line = text.split(whereSeparator: \.isNewline)
            .lazy
            .map({ $0.split(whereSeparator: \.isWhitespace).joined(separator: " ") })
            .first(where: { !$0.isEmpty })
        else { return nil }
        guard line.count > longestPreview else { return line }
        return line.prefix(longestPreview - 1)
            .trimmingCharacters(in: .whitespaces) + "…"
    }

    public static func isPlainID(_ id: String) -> Bool {
        !id.isEmpty && id.count <= 64
            && id.unicodeScalars.allSatisfy {
                CharacterSet.alphanumerics.contains($0) || $0 == "-" || $0 == "_"
            }
            && id.allSatisfy(\.isASCII)
    }
}

extension RightKitCodexThread {
    public init(id: String, rollout: URL?, name: String?, preview: String?,
                cwd: String?, parentID: String?, isHelper: Bool) {
        self.id = id
        self.rollout = rollout
        self.name = name
        self.preview = preview
        self.cwd = cwd
        self.parentID = parentID
        self.isHelper = isHelper
    }

    init(row: [String]) {
        func text(_ index: Int) -> String? {
            let value = row[index].trimmingCharacters(in: .whitespacesAndNewlines)
            return value.isEmpty ? nil : value
        }
        self.init(
            id: row[0],
            rollout: text(1).map { URL(fileURLWithPath: ($0 as NSString).expandingTildeInPath) },
            name: text(2),
            preview: text(3),
            cwd: text(4),
            parentID: text(5),
            isHelper: row.count > 6 && row[6] == "1"
        )
    }
}

public final class RightKitCodexStoreCache {
    private struct Stamp: Equatable {
        let modified: Date?
        let size: UInt64
    }

    public init() {}

    private var rolloutStamp: Stamp?
    private var rollout: URL?
    private var desktopStamp: Stamp?
    private var desktop: (title: String, updatedAt: Date, threadID: String)?
    private var threadsStamp: Stamp?
    private var threads: [RightKitCodexThread] = []
    private var rolloutStates: [String: (stamp: Stamp, state: RightKitCodexRolloutActivity.State?)] = [:]
    private var rolloutTails: [String: RightKitCodexRolloutActivity.Tail] = [:]

    public func newestRollout(in store: URL) -> URL? {
        let stamp = Self.stamp(of: store)
        if stamp == rolloutStamp, let rollout,
           FileManager.default.fileExists(atPath: rollout.path) {
            return rollout
        }
        let found = RightKitCodexThreadStore.newestRollout(in: store)
        rolloutStamp = stamp
        rollout = found
        return found
    }

    public func newestDesktopThread(in store: URL, fallbackTitle: String = "Codex")
    -> (title: String, updatedAt: Date, threadID: String)? {
        let stamp = Self.stamp(of: store)
        if stamp == desktopStamp { return desktop }
        let found = RightKitCodexThreadStore.newestDesktopThread(in: store, fallbackTitle: fallbackTitle)
        desktopStamp = stamp
        desktop = found
        return found
    }

    public func recentThreads(in store: URL) -> [RightKitCodexThread] {
        let stamp = Self.stamp(of: store)
        if stamp == threadsStamp { return threads }
        if let read = threadsRead, Date().timeIntervalSince(read) < Self.threadsHold { return threads }
        threads = RightKitCodexThreadStore.recentThreads(in: store)
        threadsStamp = stamp
        threadsRead = Date()
        return threads
    }

    public static let threadsHold: TimeInterval = 6
    private var threadsRead: Date?

    public func openRollouts(under root: URL) -> Set<String> {
        if let read = openRead, Date().timeIntervalSince(read) < Self.threadsHold { return openPaths }
        openPaths = RightKitCodexOpenRollouts.paths(under: root)
        openRead = Date()
        return openPaths
    }

    private var openPaths: Set<String> = []
    private var openRead: Date?

    public func rolloutState(of url: URL, keeping live: Set<String>) -> RightKitCodexRolloutActivity.State? {
        let stamp = Self.stamp(ofFile: url)
        if let held = rolloutStates[url.path], held.stamp == stamp {
            return held.state
        }
        var tail = rolloutTails[url.path]
        let state = RightKitCodexRolloutActivity.incrementalState(from: url, tail: &tail)
        rolloutTails = rolloutTails.filter { live.contains($0.key) }
        rolloutTails[url.path] = tail
        rolloutStates = rolloutStates.filter { live.contains($0.key) }
        rolloutStates[url.path] = (stamp, state)
        return state
    }

    private static func stamp(of url: URL) -> Stamp {
        let db = fileStamp(url.path)
        let wal = fileStamp(url.path + "-wal")
        return Stamp(modified: [db?.modified, wal?.modified].compactMap { $0 }.max(),
                     size: (db?.size ?? 0) + (wal?.size ?? 0))
    }

    private static func stamp(ofFile url: URL) -> Stamp {
        let file = fileStamp(url.path)
        return Stamp(modified: file?.modified, size: file?.size ?? 0)
    }

    public static func fileStamp(_ path: String) -> (modified: Date, size: UInt64)? {
        var info = stat()
        guard lstat(path, &info) == 0 else { return nil }
        let seconds = TimeInterval(info.st_mtimespec.tv_sec)
            + TimeInterval(info.st_mtimespec.tv_nsec) / 1_000_000_000
        return (Date(timeIntervalSince1970: seconds), UInt64(max(0, info.st_size)))
    }
}
#endif
