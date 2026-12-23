import Foundation
import os

public struct ObservedFileRevision: Codable, Equatable, Sendable {
    public let path: String
    public let etag: String
    public let observedAtMs: Int64

    public init(path: String, etag: String, observedAtMs: Int64) {
        self.path = path
        self.etag = etag
        self.observedAtMs = observedAtMs
    }
}

public actor SaveRevisionCache {
    private let log: Logger

    private var observed: [String: ObservedFileRevision] = [:]
    private let persistenceURL: URL
    private var didLoadPersistence = false

    public init(storageURL: URL, logSubsystem: String = "RightKit") {
        persistenceURL = storageURL
        log = Logger(subsystem: logSubsystem, category: "save-revision-cache")
    }

    public func recordObserved(path: String, etag: String, observedAtMs: Int64? = nil) {
        let observedAtMs = observedAtMs ?? SaveRevisionCache.nowMs()
        loadPersistenceIfNeeded()
        guard !etag.isEmpty else { return }
        observed[path] = ObservedFileRevision(path: path, etag: etag, observedAtMs: observedAtMs)
        persist()
    }

    public func observedRevision(path: String) -> ObservedFileRevision? {
        loadPersistenceIfNeeded()
        return observed[path]
    }

    public func clearObserved(path: String) {
        loadPersistenceIfNeeded()
        guard observed.removeValue(forKey: path) != nil else { return }
        persist()
    }

    private func loadPersistenceIfNeeded() {
        guard !didLoadPersistence else { return }
        didLoadPersistence = true
        guard let data = try? Data(contentsOf: persistenceURL),
              let snapshot = try? JSONDecoder().decode([String: ObservedFileRevision].self, from: data)
        else { return }
        observed = snapshot
    }

    private func persist() {
        guard let data = try? JSONEncoder().encode(observed) else { return }
        let parent = persistenceURL.deletingLastPathComponent()
        do {
            try FileManager.default.createDirectory(at: parent, withIntermediateDirectories: true)
            try data.write(
                to: persistenceURL,
                options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication]
            )
        } catch {
            log.error("save_revision_cache_persist_failed")
        }
    }

    static func nowMs() -> Int64 {
        Int64(Date().timeIntervalSince1970 * 1000)
    }
}
