import Foundation

/// The files two local processes talk through: one JSON command per file in `directory`, one result
/// of the same name in `directory/results`, results kept for a minute.
public struct RightKitCommandFileQueue: Sendable {
    public let directory: URL
    private static let resultLife: TimeInterval = 60

    public init(directory: URL) {
        self.directory = directory
    }

    public func prepare() {
        try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    }

    /// Waiting command files, oldest name first.
    public func pending() -> [URL] {
        let files = (try? FileManager.default.contentsOfDirectory(
            at: directory, includingPropertiesForKeys: nil)) ?? []
        return files.filter { $0.pathExtension == "json" }
            .sorted { $0.lastPathComponent < $1.lastPathComponent }
    }

    public func writeResult(for file: URL, _ result: [String: String]) -> Bool {
        let folder = directory.appendingPathComponent("results", isDirectory: true)
        do {
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            for old in (try? FileManager.default.contentsOfDirectory(
                at: folder, includingPropertiesForKeys: [.contentModificationDateKey])) ?? [] {
                let modified = (try? old.resourceValues(forKeys: [.contentModificationDateKey]))?
                    .contentModificationDate
                if let modified, Date().timeIntervalSince(modified) > Self.resultLife {
                    try? FileManager.default.removeItem(at: old)
                }
            }
            let data = try JSONSerialization.data(withJSONObject: result)
            let name = file.deletingPathExtension().lastPathComponent + ".json"
            try data.write(to: folder.appendingPathComponent(name), options: .atomic)
            return true
        } catch {
            return false
        }
    }
}

/// Publishes a state file for another process: requests are coalesced, sooner while somebody is
/// looking, and unchanged bytes are not written again unless the request was urgent.
@MainActor
public final class RightKitStateFileWriter {
    private let url: URL
    private let looking: () -> Bool
    private let encode: () -> Data?
    private let written: () -> Void
    private let failed: (NSError) -> Void
    private var pendingWrite: DispatchWorkItem?
    private var pendingUrgent = false
    private var lastWriteAt = Date.distantPast
    private var lastWritten: Data?
    private var failing = false

    /// `failed` is called once per run of failures.
    public init(url: URL,
                looking: @escaping () -> Bool,
                encode: @escaping () -> Data?,
                written: @escaping () -> Void,
                failed: @escaping (NSError) -> Void) {
        self.url = url
        self.looking = looking
        self.encode = encode
        self.written = written
        self.failed = failed
    }

    public func schedule(urgent: Bool = false) {
        let soon = urgent || looking()
        if pendingWrite != nil {
            if pendingUrgent || !soon { return }
            pendingWrite?.cancel()
        }
        let work = DispatchWorkItem { [weak self] in
            MainActor.assumeIsolated {
                guard let self else { return }
                let urgent = self.pendingUrgent
                self.pendingWrite = nil
                self.pendingUrgent = false
                self.write(force: urgent)
            }
        }
        pendingWrite = work
        pendingUrgent = urgent
        let wait = soon ? 0.2 : max(0.2, lastWriteAt.addingTimeInterval(5).timeIntervalSinceNow)
        DispatchQueue.main.asyncAfter(deadline: .now() + wait, execute: work)
    }

    public func cancel() {
        pendingWrite?.cancel()
    }

    public func write(force: Bool = false) {
        lastWriteAt = Date()
        guard let data = encode() else { return }
        if !force, data == lastWritten, FileManager.default.fileExists(atPath: url.path) { return }
        do {
            try FileManager.default.createDirectory(at: url.deletingLastPathComponent(),
                                                    withIntermediateDirectories: true)
            try data.write(to: url, options: .atomic)
        } catch {
            if !failing {
                failing = true
                failed(error as NSError)
            }
            return
        }
        failing = false
        lastWritten = data
        written()
    }
}
