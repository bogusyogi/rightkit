import Foundation

/// How often and how recently each launcher key was used, kept in one JSON file the host names.
/// A use counts half after two weeks.
@MainActor
public final class RightKitLauncherUsage {
    private struct Record: Codable {
        var count: Double
        var last: Date
    }

    private let fileURL: URL
    private var records: [String: Record] = [:]
    private var loaded = false
    private var preloading = false
    private var pendingSave: DispatchWorkItem?

    public init(fileURL: URL) {
        self.fileURL = fileURL
    }

    public func bonus(for key: String) -> Int {
        guard loaded, let record = records[key] else { return 0 }
        return Int(min(decayed(record, at: Date()), 20) * 4)
    }

    public func top(prefix: String, limit: Int) -> [String] {
        loadIfNeeded()
        let now = Date()
        return records
            .filter { $0.key.hasPrefix(prefix) }
            .sorted { decayed($0.value, at: now) > decayed($1.value, at: now) }
            .prefix(limit)
            .map { String($0.key.dropFirst(prefix.count)) }
    }

    public func record(_ key: String) {
        loadIfNeeded()
        var record = records[key] ?? Record(count: 0, last: Date())
        record.count += 1
        record.last = Date()
        records[key] = record
        scheduleSave()
    }

    private func decayed(_ record: Record, at now: Date) -> Double {
        let days = max(0, now.timeIntervalSince(record.last)) / 86_400
        return record.count / (1 + days / 14)
    }

    private func loadIfNeeded() {
        guard !loaded else { return }
        loaded = true
        guard let saved = Self.readFile(fileURL) else { return }
        records = saved
    }

    nonisolated private static func readFile(_ url: URL) -> [String: Record]? {
        guard let data = try? Data(contentsOf: url),
              let saved = try? JSONDecoder().decode([String: Record].self, from: data) else { return nil }
        return saved
    }

    public func preload() {
        guard !loaded, !preloading else { return }
        preloading = true
        let url = fileURL
        DispatchQueue.global(qos: .utility).async { [weak self] in
            let saved = Self.readFile(url)
            DispatchQueue.main.async { [weak self] in
                MainActor.assumeIsolated {
                    guard let self else { return }
                    self.preloading = false
                    guard !self.loaded else { return }
                    self.loaded = true
                    if let saved { self.records = saved }
                }
            }
        }
    }

    private func scheduleSave() {
        pendingSave?.cancel()
        let work = DispatchWorkItem { [weak self] in
            MainActor.assumeIsolated { self?.save() }
        }
        pendingSave = work
        DispatchQueue.main.asyncAfter(deadline: .now() + 2, execute: work)
    }

    private func save() {
        try? FileManager.default.createDirectory(
            at: fileURL.deletingLastPathComponent(), withIntermediateDirectories: true)
        guard let data = try? JSONEncoder().encode(records) else { return }
        try? data.write(to: fileURL, options: .atomic)
    }
}
