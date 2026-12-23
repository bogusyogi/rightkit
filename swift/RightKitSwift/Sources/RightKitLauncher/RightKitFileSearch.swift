import Foundation

@MainActor
public final class RightKitFileSearch {
    public typealias Engine = @Sendable (_ query: String, _ folders: [String], _ limit: Int) async -> Data?
    public struct Hit: Equatable, Sendable {
        public let url: URL
        public let isDirectory: Bool
    }

    public enum Cut: Sendable {
        case indexNotReady
        case walkLimit
    }

    private final class Stop: @unchecked Sendable {
        private let lock = NSLock()
        private var value = false
        var isSet: Bool { lock.lock(); defer { lock.unlock() }; return value }
        func set() { lock.lock(); value = true; lock.unlock() }
    }

    public static let debounceDelay: TimeInterval = 0.08
    public nonisolated static let walkSeconds: TimeInterval = 0.35
    public nonisolated static let walkEntries = 40_000

    private var running: Task<Void, Never>?
    private var stop: Stop?
    private var debounce: DispatchWorkItem?
    private var generation = 0
    private let limit = 6
    private let readLimit = 80
    private let engine: Engine

    public init(engine: @escaping Engine) {
        self.engine = engine
    }

    public func search(_ text: String, folders: [String], completion: @escaping ([Hit], Cut?) -> Void) {
        cancel()
        let trimmed = text.trimmingCharacters(in: .whitespaces)
        guard trimmed.count >= 2, !folders.isEmpty else { completion([], nil); return }
        generation += 1
        let mine = generation
        let work = DispatchWorkItem { [weak self] in
            MainActor.assumeIsolated {
                guard let self, self.generation == mine else { return }
                self.checkFolders(trimmed, folders: folders, generation: mine, completion: completion)
            }
        }
        debounce = work
        DispatchQueue.main.asyncAfter(deadline: .now() + Self.debounceDelay, execute: work)
    }

    public func cancel() {
        generation += 1
        debounce?.cancel()
        debounce = nil
        running?.cancel()
        running = nil
        stop?.set()
        stop = nil
    }

    private func checkFolders(_ text: String, folders: [String], generation mine: Int,
                              completion: @escaping ([Hit], Cut?) -> Void) {
        let limit = self.limit
        let readLimit = self.readLimit
        let stop = Stop()
        let engine = self.engine
        self.stop = stop
        running = Task { [weak self] in
            var hits = await Self.engineHits(text, folders: folders, limit: limit, readLimit: readLimit, engine: engine)
            let indexReady = hits != nil
            var cut: Cut?
            if hits?.isEmpty ?? true {
                let walked = await Self.offMain {
                    Self.walkFolders(folders, text: text, limit: limit, stop: stop)
                }
                hits = walked.hits
                if walked.capped { cut = indexReady ? .walkLimit : .indexNotReady }
            }
            guard !Task.isCancelled, let self, self.generation == mine else { return }
            completion(hits ?? [], cut)
        }
    }

    nonisolated private static func offMain<T: Sendable>(_ work: @escaping @Sendable () -> T) async -> T {
        await withCheckedContinuation { continuation in
            DispatchQueue.global(qos: .userInitiated).async { continuation.resume(returning: work()) }
        }
    }

    nonisolated private static func excluded(_ path: String) -> Bool {
        path.contains("/Library/") || path.contains("/.") || path.hasSuffix(".app") || path.contains(".app/")
    }

    nonisolated private static func ranked(_ rows: [(path: String, isDirectory: Bool)], text: String,
                                           limit: Int) -> [Hit] {
        rows.map { row -> (Int, String, Bool) in
            let name = (row.path as NSString).lastPathComponent
            return (rank(name: name, text: text) ?? 3, row.path, row.isDirectory)
        }.sorted { $0.0 != $1.0 ? $0.0 < $1.0 : $0.1 < $1.1 }
            .prefix(limit)
            .map { Hit(url: URL(fileURLWithPath: $0.1), isDirectory: $0.2) }
    }

    private static func engineHits(_ text: String, folders: [String], limit: Int, readLimit: Int,
                                   engine: Engine) async -> [Hit]? {
        guard let data = await engine(text, folders, readLimit) else { return nil }
        return await offMain {
            guard let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
                  object["ready"] as? Bool == true,
                  let rows = object["rows"] as? [[String: Any]]
            else { return nil }
            let kept = rows.compactMap { row -> (path: String, isDirectory: Bool)? in
                guard let path = row["path"] as? String, !excluded(path) else { return nil }
                return (path, row["is_dir"] as? Bool ?? false)
            }
            return ranked(kept, text: text, limit: limit)
        }
    }

    nonisolated private static func walkFolders(_ folders: [String], text: String, limit: Int,
                                                stop: Stop) -> (hits: [Hit], capped: Bool) {
        let deadline = Date().addingTimeInterval(walkSeconds)
        let needle = text.lowercased()
        let fm = FileManager.default
        var queue = folders.filter { fm.fileExists(atPath: $0) }
        var rows: [(path: String, isDirectory: Bool)] = []
        var seen = 0
        var head = 0
        while head < queue.count, rows.count < 400 {
            let dir = queue[head]
            head += 1
            guard let names = try? fm.contentsOfDirectory(atPath: dir) else { continue }
            for name in names where !name.hasPrefix(".") {
                seen += 1
                if seen > walkEntries || stop.isSet || Date() > deadline {
                    return (ranked(rows, text: text, limit: limit), true)
                }
                let path = (dir as NSString).appendingPathComponent(name)
                var isDir: ObjCBool = false
                guard fm.fileExists(atPath: path, isDirectory: &isDir) else { continue }
                let package = name.hasSuffix(".app") || name.hasSuffix(".photoslibrary")
                    || name.hasSuffix(".bundle") || name.hasSuffix(".framework")
                if name.lowercased().contains(needle), !excluded(path) {
                    rows.append((path, isDir.boolValue))
                }
                if isDir.boolValue, !package, name != "Library", name != "node_modules" { queue.append(path) }
            }
        }
        return (ranked(rows, text: text, limit: limit), head < queue.count)
    }

    nonisolated private static func rank(name: String, text: String) -> Int? {
        let lowered = name.lowercased()
        let needle = text.lowercased()
        if lowered.hasPrefix(needle) { return 0 }
        guard lowered.contains(needle) else { return nil }
        for separator in [" ", "-", "_", "."] where lowered.contains(separator + needle) { return 1 }
        return 2
    }
}
