import Foundation

public enum RightKitClaudeTranscript {
    public enum Turn: Equatable, Sendable { case inFlight, finished }

    public static let tailBytes = 64 * 1024

    public static func projectSlug(forCWD cwd: String) -> String {
        String(cwd.map { $0 == "/" || $0 == "." ? "-" : $0 })
    }

    public static func transcript(
        forSessionID sessionID: String,
        cwd: String,
        in projects: URL,
        scanning: Bool,
        fileManager: FileManager = .default
    ) -> URL? {
        let file = sessionID + ".jsonl"
        let direct = projects
            .appendingPathComponent(projectSlug(forCWD: cwd))
            .appendingPathComponent(file)
        if fileManager.fileExists(atPath: direct.path) { return direct }
        guard scanning else { return nil }

        let folders = (try? fileManager.contentsOfDirectory(atPath: projects.path)) ?? []
        for folder in folders {
            let candidate = projects
                .appendingPathComponent(folder)
                .appendingPathComponent(file)
            if fileManager.fileExists(atPath: candidate.path) { return candidate }
        }
        return nil
    }

    public static func turn(at url: URL, bytes: Int = tailBytes) -> Turn? {
        tail(of: url, bytes: bytes).flatMap(turn(inTail:))
    }

    public static func tail(of url: URL, bytes: Int = tailBytes) -> Data? {
        guard let handle = try? FileHandle(forReadingFrom: url) else { return nil }
        defer { try? handle.close() }
        guard let end = try? handle.seekToEnd() else { return nil }
        let start = end > UInt64(bytes) ? end - UInt64(bytes) : 0
        guard (try? handle.seek(toOffset: start)) != nil else { return nil }
        return try? handle.readToEnd()
    }

    public static func turn(inTail data: Data) -> Turn? {
        let lines = data.split(separator: UInt8(ascii: "\n"), omittingEmptySubsequences: true)
        for line in lines.reversed() {
            guard let json = (try? JSONSerialization.jsonObject(with: Data(line)))
                    as? [String: Any] else { continue }
            if json["isSidechain"] as? Bool == true { continue }

            switch json["type"] as? String {
            case "assistant":
                let message = json["message"] as? [String: Any]
                return message?["stop_reason"] as? String == "tool_use" ? .inFlight : .finished
            case "user":
                return isInterruption(json) ? .finished : .inFlight
            default:
                continue
            }
        }
        return nil
    }

    private static let interruption = "[Request interrupted by user"

    public static func isInterruption(_ json: [String: Any]) -> Bool {
        guard let message = json["message"] as? [String: Any] else { return false }
        switch message["content"] {
        case let text as String:
            return text.hasPrefix(interruption)
        case let blocks as [Any]:
            return blocks.contains { block in
                ((block as? [String: Any])?["text"] as? String)?.hasPrefix(interruption) == true
            }
        default:
            return false
        }
    }
}

public final class RightKitClaudeTranscriptReader {
    private struct Cached {
        let modified: Date
        let size: UInt64
        let turn: RightKitClaudeTranscript.Turn?
    }

    private let projects: URL
    private let fileManager: FileManager
    private var paths: [String: URL] = [:]
    private var cache: [String: Cached] = [:]
    private var entered: [String: (turn: RightKitClaudeTranscript.Turn, at: Date)] = [:]
    private var scanned: Set<String> = []
    private var lastSeen: [String: Date] = [:]
    private var lastPrune = Date()
    private static let pruneAfter: TimeInterval = 3600
    private static let maxSessions = 200

    private func pruneIfNeeded(now: Date) {
        guard lastSeen.count > Self.maxSessions || now.timeIntervalSince(lastPrune) > 300 else { return }
        lastPrune = now
        var drop = Set(lastSeen.filter { now.timeIntervalSince($0.value) > Self.pruneAfter }.keys)
        let remaining = lastSeen.count - drop.count
        if remaining > Self.maxSessions {
            let oldest = lastSeen.filter { !drop.contains($0.key) }
                .sorted { $0.value < $1.value }.prefix(remaining - Self.maxSessions)
            drop.formUnion(oldest.map(\.key))
        }
        for id in drop {
            lastSeen[id] = nil; paths[id] = nil; cache[id] = nil; entered[id] = nil; scanned.remove(id)
        }
    }

    public init(projects: URL, fileManager: FileManager = .default) {
        self.projects = projects
        self.fileManager = fileManager
    }

    public func activity(sessionID: String, cwd: String) -> (turn: RightKitClaudeTranscript.Turn, since: Date)? {
        let now = Date()
        lastSeen[sessionID] = now
        pruneIfNeeded(now: now)
        guard let url = path(sessionID: sessionID, cwd: cwd),
              let attributes = try? fileManager.attributesOfItem(atPath: url.path),
              let modified = attributes[.modificationDate] as? Date
        else { return nil }
        let size = (attributes[.size] as? NSNumber)?.uint64Value ?? 0

        let turn: RightKitClaudeTranscript.Turn?
        if let cached = cache[sessionID], cached.modified == modified, cached.size == size {
            turn = cached.turn
        } else {
            turn = RightKitClaudeTranscript.turn(at: url)
            cache[sessionID] = Cached(modified: modified, size: size, turn: turn)
        }

        guard let turn else { return nil }
        if let previous = entered[sessionID], previous.turn == turn {
            return (turn, previous.at)
        }
        entered[sessionID] = (turn, modified)
        return (turn, modified)
    }

    private func path(sessionID: String, cwd: String) -> URL? {
        if let known = paths[sessionID] { return known }
        let scanning = !scanned.contains(sessionID)
        guard let found = RightKitClaudeTranscript.transcript(
            forSessionID: sessionID, cwd: cwd, in: projects,
            scanning: scanning, fileManager: fileManager
        ) else {
            if scanning { scanned.insert(sessionID) }
            return nil
        }
        paths[sessionID] = found
        return found
    }
}
