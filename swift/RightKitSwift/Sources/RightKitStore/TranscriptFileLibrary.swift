import Foundation

public enum TranscriptLibraryMutationOrigin: Equatable, Sendable {
    case local
    case hydration
    case cloudMerge
}

/// The host supplies the wording.
public enum TranscriptLibraryError: Error, Equatable, Sendable {
    case unreadable
    case writeFailed
}

public struct LibraryTranscript: Codable, Identifiable, Equatable, Sendable {
    public let id: UUID
    public var text: String
    public var rawText: String
    public var createdAt: Date
    public var updatedAt: Date
    public var source: String
    public var audioRelativePath: String?
    public var tags: [String]
    public var folder: String?
    public var metadata: [String: String]
    public var originDeviceID: String? = nil

    public init(
        id: UUID, text: String, rawText: String, createdAt: Date, updatedAt: Date, source: String,
        audioRelativePath: String?, tags: [String], folder: String?, metadata: [String: String],
        originDeviceID: String? = nil
    ) {
        self.id = id
        self.text = text
        self.rawText = rawText
        self.createdAt = createdAt
        self.updatedAt = updatedAt
        self.source = source
        self.audioRelativePath = audioRelativePath
        self.tags = tags
        self.folder = folder
        self.metadata = metadata
        self.originDeviceID = originDeviceID
    }
}

public struct TranscriptLibraryConfiguration: Sendable {
    public var directory: URL
    public var fileName: String
    public var audioDirectoryName: String
    public var defaultSource: String
    public var didMutate: Notification.Name
    public var markdownTitle: String
    public var dedupeDoneKey: String
    public var dedupeSource: String
    public var deviceID: @Sendable () -> String
    public var trace: @Sendable (String, [String: Any]) -> Void

    public init(
        directory: URL,
        fileName: String,
        audioDirectoryName: String,
        defaultSource: String,
        didMutate: Notification.Name,
        markdownTitle: String,
        dedupeDoneKey: String,
        dedupeSource: String,
        deviceID: @escaping @Sendable () -> String,
        trace: @escaping @Sendable (String, [String: Any]) -> Void = { _, _ in }
    ) {
        self.directory = directory
        self.fileName = fileName
        self.audioDirectoryName = audioDirectoryName
        self.defaultSource = defaultSource
        self.didMutate = didMutate
        self.markdownTitle = markdownTitle
        self.dedupeDoneKey = dedupeDoneKey
        self.dedupeSource = dedupeSource
        self.deviceID = deviceID
        self.trace = trace
    }
}

/// Transcript history as one ISO-8601 JSON array, written atomically under file protection.
/// An unreadable or undecodable file blocks every write, so history is never overwritten.
public final class TranscriptFileLibrary: @unchecked Sendable {
    public let configuration: TranscriptLibraryConfiguration

    private static let protectionClass = FileProtectionType.completeUntilFirstUserAuthentication
    private static let writeProtectionOption = writingOption(for: protectionClass)

    private static func writingOption(for protection: FileProtectionType) -> Data.WritingOptions {
        switch protection {
        case .complete: return .completeFileProtection
        case .completeUnlessOpen: return .completeFileProtectionUnlessOpen
        case .completeUntilFirstUserAuthentication: return .completeFileProtectionUntilFirstUserAuthentication
        default: return .noFileProtection
        }
    }

    private let lock = NSLock()
    private let fileURL: URL
    private let encoder: JSONEncoder
    private let decoder: JSONDecoder
    private var cachedRecords: [LibraryTranscript]?
    private var cachedFileStamp: (Date, UInt64)?
    private var loadBlocked = false
    private var recordIndex: [UUID: LibraryTranscript] = [:]

    public init(configuration: TranscriptLibraryConfiguration, fileURL: URL? = nil) {
        self.configuration = configuration
        let root = fileURL?.deletingLastPathComponent() ?? configuration.directory
        self.fileURL = fileURL ?? root.appendingPathComponent(configuration.fileName)
        self.encoder = JSONEncoder()
        self.decoder = JSONDecoder()
        encoder.dateEncodingStrategy = .iso8601
        decoder.dateDecodingStrategy = .iso8601
        try? FileManager.default.createDirectory(
            at: root,
            withIntermediateDirectories: true,
            attributes: [.protectionKey: Self.protectionClass]
        )
    }

    public func isForeignOrigin(_ record: LibraryTranscript) -> Bool {
        guard let origin = record.originDeviceID else { return false }
        return origin != configuration.deviceID()
    }

    public func all() -> [LibraryTranscript] {
        lock.lock(); defer { lock.unlock() }
        _ = load()
        return recordIndex.values.sorted {
            if $0.createdAt != $1.createdAt { return $0.createdAt > $1.createdAt }
            return $0.id.uuidString > $1.id.uuidString
        }
    }

    public func search(_ query: String, tags: Set<String> = [], folder: String? = nil) -> [LibraryTranscript] {
        let normalized = query.trimmingCharacters(in: .whitespacesAndNewlines)
        return all().filter { item in
            let matchesText = normalized.isEmpty ||
                item.text.range(of: normalized, options: [.caseInsensitive, .diacriticInsensitive]) != nil
            let matchesTags = tags.isEmpty || tags.isSubset(of: Set(item.tags))
            let matchesFolder = folder == nil || item.folder == folder
            return matchesText && matchesTags && matchesFolder
        }
    }

    @discardableResult
    public func upsert(
        id: UUID = UUID(),
        text: String,
        rawText: String? = nil,
        createdAt: Date = Date(),
        source: String? = nil,
        audioURL: URL? = nil,
        tags: [String] = [],
        folder: String? = nil,
        metadata: [String: String] = [:],
        mutationOrigin: TranscriptLibraryMutationOrigin = .local
    ) throws -> LibraryTranscript {
        let value: LibraryTranscript = try lock.withLock {
            guard load() else { throw TranscriptLibraryError.unreadable }
            let now = Date()
            let stagedAudio = try audioURL.map { try stageAudio(from: $0, id: id) }
            let existing = recordIndex[id]
            let value = LibraryTranscript(
                id: id,
                text: text,
                rawText: rawText ?? text,
                createdAt: existing?.createdAt ?? createdAt,
                updatedAt: now,
                source: source ?? configuration.defaultSource,
                audioRelativePath: stagedAudio?.relativePath,
                tags: Array(Set(tags.map(Self.normalizedTag))).sorted(),
                folder: folder?.trimmingCharacters(in: .whitespacesAndNewlines),
                metadata: metadata,
                originDeviceID: existing?.originDeviceID ?? configuration.deviceID()
            )
            recordIndex[id] = value
            if !save(Array(recordIndex.values)) {
                recordIndex[id] = existing
                if let copiedURL = stagedAudio?.copiedURL {
                    try? FileManager.default.removeItem(at: copiedURL)
                }
                configuration.trace("transcript_library_upsert_save_failed", ["id": id.uuidString])
                throw TranscriptLibraryError.writeFailed
            }
            return value
        }
        postMutationIfNeeded([id], origin: mutationOrigin)
        return value
    }

    @discardableResult
    public func update(
        _ id: UUID,
        mutationOrigin: TranscriptLibraryMutationOrigin = .local,
        _ change: (inout LibraryTranscript) -> Void
    ) -> Bool {
        let updated: Bool = lock.withLock {
            guard load() else { return false }
            guard let original = recordIndex[id] else { return false }
            guard !isForeignOrigin(original) else { return false }
            var record = original
            change(&record)
            record.updatedAt = Date()
            record.tags = Array(Set(record.tags.map(Self.normalizedTag))).sorted()
            recordIndex[id] = record
            guard save(Array(recordIndex.values)) else {
                recordIndex[id] = original
                configuration.trace("transcript_library_update_save_failed", ["id": id.uuidString])
                return false
            }
            return true
        }
        if updated {
            postMutationIfNeeded([id], origin: mutationOrigin)
        }
        return updated
    }

    @discardableResult
    public func remove(_ id: UUID, mutationOrigin: TranscriptLibraryMutationOrigin = .local) -> Bool {
        let result: (ok: Bool, didRemove: Bool) = lock.withLock {
            guard load() else { return (false, false) }
            guard let original = recordIndex[id] else { return (true, false) }
            guard !isForeignOrigin(original) else {
                configuration.trace("transcript_library_delete_rejected_foreign_origin", ["id": id.uuidString])
                return (false, false)
            }
            recordIndex[id] = nil
            guard save(Array(recordIndex.values)) else {
                recordIndex[id] = original
                configuration.trace("transcript_library_delete_failed", ["id": id.uuidString])
                return (false, false)
            }
            return (true, true)
        }
        if result.didRemove {
            postMutationIfNeeded([id], origin: mutationOrigin)
        }
        return result.ok
    }

    @discardableResult
    public func removeBatch(_ ids: Set<UUID>, mutationOrigin: TranscriptLibraryMutationOrigin = .local) -> Bool {
        let result: (ok: Bool, removedIDs: Set<UUID>) = lock.withLock {
            guard load() else { return (false, []) }
            var removed: [UUID: LibraryTranscript] = [:]
            for id in ids {
                guard let original = recordIndex[id] else { continue }
                guard !isForeignOrigin(original) else {
                    configuration.trace("transcript_library_delete_rejected_foreign_origin", ["id": id.uuidString])
                    continue
                }
                removed[id] = original
                recordIndex[id] = nil
            }
            guard !removed.isEmpty else { return (true, []) }
            guard save(Array(recordIndex.values)) else {
                for (id, original) in removed { recordIndex[id] = original }
                configuration.trace("transcript_library_delete_failed", ["count": removed.count])
                return (false, [])
            }
            return (true, Set(removed.keys))
        }
        if !result.removedIDs.isEmpty {
            postMutationIfNeeded(result.removedIDs, origin: mutationOrigin)
        }
        return result.ok
    }

    @discardableResult
    public func removeForCloudSync(_ id: UUID) -> Bool {
        lock.lock(); defer { lock.unlock() }
        guard load() else { return false }
        guard let original = recordIndex[id] else { return true }
        recordIndex[id] = nil
        guard save(Array(recordIndex.values)) else {
            recordIndex[id] = original
            return false
        }
        return true
    }

    @discardableResult
    public func replaceAll(
        _ records: [LibraryTranscript],
        mutationOrigin: TranscriptLibraryMutationOrigin = .local,
        cloudTombstones: () -> Set<UUID> = { [] }
    ) -> Bool {
        let savedIDs: Set<UUID>? = lock.withLock {
            guard load() else { return nil }
            var values = deduplicatedByID(records)
            if mutationOrigin == .cloudMerge {
                var merged = Self.indexByID(values)
                var order = values.map(\.id)
                for current in recordIndex.values {
                    if let incoming = merged[current.id] {
                        if current.updatedAt > incoming.updatedAt { merged[current.id] = current }
                    } else {
                        merged[current.id] = current
                        order.append(current.id)
                    }
                }
                values = order.compactMap { merged[$0] }
                let blocked = cloudTombstones()
                values = deduplicatedByID(values).filter { !blocked.contains($0.id) }
            }
            guard save(values) else { return nil }
            return Set(values.map(\.id))
        }
        guard let savedIDs else { return false }
        postMutationIfNeeded(savedIDs, origin: mutationOrigin)
        return true
    }

    public struct BatchUpsertRequest: Sendable {
        public let id: UUID
        public let text: String
        public let rawText: String?
        public let createdAt: Date
        public let source: String?
        public let tags: [String]
        public let folder: String?
        public let metadata: [String: String]

        public init(
            id: UUID,
            text: String,
            rawText: String? = nil,
            createdAt: Date = Date(),
            source: String? = nil,
            tags: [String] = [],
            folder: String? = nil,
            metadata: [String: String] = [:]
        ) {
            self.id = id
            self.text = text
            self.rawText = rawText
            self.createdAt = createdAt
            self.source = source
            self.tags = tags
            self.folder = folder
            self.metadata = metadata
        }
    }

    @discardableResult
    public func upsertBatch(
        _ requests: [BatchUpsertRequest],
        mutationOrigin: TranscriptLibraryMutationOrigin = .local
    ) -> [LibraryTranscript] {
        guard !requests.isEmpty else { return [] }
        let written: [LibraryTranscript] = lock.withLock {
            guard load() else { return [] }
            var byID = recordIndex
            let now = Date()
            var written: [LibraryTranscript] = []
            written.reserveCapacity(requests.count)
            for request in requests {
                let existing = byID[request.id]
                let value = LibraryTranscript(
                    id: request.id,
                    text: request.text,
                    rawText: request.rawText ?? request.text,
                    createdAt: existing?.createdAt ?? request.createdAt,
                    updatedAt: now,
                    source: request.source ?? configuration.defaultSource,
                    audioRelativePath: existing?.audioRelativePath,
                    tags: Array(Set(request.tags.map(Self.normalizedTag))).sorted(),
                    folder: request.folder?.trimmingCharacters(in: .whitespacesAndNewlines),
                    metadata: request.metadata,
                    originDeviceID: existing?.originDeviceID ?? configuration.deviceID()
                )
                byID[request.id] = value
                written.append(value)
            }
            guard save(Array(byID.values)) else {
                configuration.trace("transcript_library_batch_save_failed", ["count": requests.count])
                return []
            }
            return written
        }
        if !written.isEmpty {
            postMutationIfNeeded(Set(written.map(\.id)), origin: mutationOrigin)
        }
        return written
    }

    /// One-time removal of records a source delivered twice (same creation instant and raw text).
    public func deduplicateLegacyTransfers() {
        lock.lock(); defer { lock.unlock() }
        guard !UserDefaults.standard.bool(forKey: configuration.dedupeDoneKey) else { return }
        guard load() else { return }
        let records = recordIndex.values.sorted { $0.updatedAt > $1.updatedAt }
        var seen = Set<String>()
        var retained: [LibraryTranscript] = []
        retained.reserveCapacity(records.count)
        for record in records {
            guard record.source.caseInsensitiveCompare(configuration.dedupeSource) == .orderedSame else {
                retained.append(record)
                continue
            }
            let transferKey = "\(record.createdAt.timeIntervalSinceReferenceDate.bitPattern):\(record.rawText)"
            guard seen.insert(transferKey).inserted else { continue }
            retained.append(record)
        }
        if retained.count != records.count {
            guard save(retained) else {
                configuration.trace("transcript_library_dedupe_save_failed", ["count": retained.count])
                return
            }
        }
        UserDefaults.standard.set(true, forKey: configuration.dedupeDoneKey)
    }

    private func postMutationIfNeeded(_ ids: Set<UUID>, origin: TranscriptLibraryMutationOrigin) {
        guard !ids.isEmpty, origin != .cloudMerge else { return }
        NotificationCenter.default.post(
            name: configuration.didMutate,
            object: nil,
            userInfo: ["ids": ids.map(\.uuidString)]
        )
    }

    public func audioURL(for item: LibraryTranscript) -> URL? {
        guard let path = item.audioRelativePath else { return nil }
        return configuration.directory.appendingPathComponent(path)
    }

    public func exportJSON(_ records: [LibraryTranscript]? = nil) throws -> Data {
        try encoder.encode(records ?? all())
    }

    public func exportMarkdown(_ records: [LibraryTranscript]? = nil) -> String {
        let values = (records ?? all()).sorted { $0.createdAt < $1.createdAt }
        guard !values.isEmpty else { return "# \(configuration.markdownTitle)\n\n_No transcripts._\n" }
        var lines = ["# \(configuration.markdownTitle)", ""]
        for item in values {
            lines.append("## \(item.createdAt.formatted(.iso8601.year().month().day().time(includingFractionalSeconds: false)))")
            if !item.tags.isEmpty { lines.append("Tags: \(item.tags.joined(separator: ", "))") }
            lines.append("")
            lines.append(item.text)
            lines.append("")
        }
        return lines.joined(separator: "\n")
    }

    private func fileStamp() -> (Date, UInt64)? {
        guard let attrs = try? FileManager.default.attributesOfItem(atPath: fileURL.path),
              let mtime = attrs[.modificationDate] as? Date,
              let size = attrs[.size] as? UInt64 else { return nil }
        return (mtime, size)
    }

    @discardableResult
    private func load() -> Bool {
        guard FileManager.default.fileExists(atPath: fileURL.path) else {
            cachedRecords = []
            cachedFileStamp = nil
            recordIndex = [:]
            loadBlocked = false
            return true
        }
        let stamp = fileStamp()
        if cachedRecords != nil, let cachedFileStamp, let stamp, cachedFileStamp == stamp {
            loadBlocked = false
            return true
        }
        guard let data = try? Data(contentsOf: fileURL) else {
            configuration.trace("transcript_library_read_failed", [:])
            cachedRecords = nil
            cachedFileStamp = nil
            loadBlocked = true
            return false
        }
        do {
            let records = try decoder.decode([LibraryTranscript].self, from: data)
            cachedRecords = records
            cachedFileStamp = stamp
            recordIndex = Self.indexByID(records)
            loadBlocked = false
            return true
        } catch {
            configuration.trace("transcript_library_decode_failed", [
                "error": String(error.localizedDescription.prefix(200)),
            ])
            cachedRecords = nil
            cachedFileStamp = nil
            loadBlocked = true
            return false
        }
    }

    private func deduplicatedByID(_ records: [LibraryTranscript]) -> [LibraryTranscript] {
        Array(Self.indexByID(records).values)
    }

    private static func indexByID(_ records: [LibraryTranscript]) -> [UUID: LibraryTranscript] {
        var byID: [UUID: LibraryTranscript] = [:]
        byID.reserveCapacity(records.count)
        for record in records {
            guard let current = byID[record.id] else {
                byID[record.id] = record
                continue
            }
            if record.updatedAt > current.updatedAt ||
               (record.updatedAt == current.updatedAt && record.createdAt > current.createdAt) ||
               (record.updatedAt == current.updatedAt && record.createdAt == current.createdAt &&
                record.rawText > current.rawText) {
                byID[record.id] = record
            }
        }
        return byID
    }

    @discardableResult
    private func save(_ records: [LibraryTranscript]) -> Bool {
        guard !loadBlocked else {
            configuration.trace("transcript_library_save_blocked_unreadable", ["count": records.count])
            return false
        }
        guard let data = try? encoder.encode(records) else {
            configuration.trace("transcript_library_encode_failed", ["count": records.count])
            return false
        }
        let temporary = fileURL.appendingPathExtension("tmp")
        do {
            try data.write(to: temporary, options: [.atomic, Self.writeProtectionOption])
            if FileManager.default.fileExists(atPath: fileURL.path) {
                _ = try FileManager.default.replaceItemAt(fileURL, withItemAt: temporary)
            } else {
                try FileManager.default.moveItem(at: temporary, to: fileURL)
            }
            cachedRecords = records
            cachedFileStamp = fileStamp()
            recordIndex = Self.indexByID(records)
            return true
        } catch {
            try? FileManager.default.removeItem(at: temporary)
            configuration.trace("transcript_library_save_failed", [
                "error": String(error.localizedDescription.prefix(200)),
            ])
            return false
        }
    }

    private static func normalizedTag(_ value: String) -> String {
        value.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
    }

    private func stageAudio(from url: URL, id: UUID) throws -> (relativePath: String, copiedURL: URL?) {
        let audioRoot = configuration.directory.appendingPathComponent(configuration.audioDirectoryName, isDirectory: true)
        if url.standardizedFileURL.deletingLastPathComponent() == audioRoot.standardizedFileURL {
            guard FileManager.default.fileExists(atPath: url.path) else {
                configuration.trace("transcript_library_audio_missing", ["id": id.uuidString])
                throw TranscriptLibraryError.writeFailed
            }
            return ("\(configuration.audioDirectoryName)/\(url.lastPathComponent)", nil)
        }
        do {
            try FileManager.default.createDirectory(
                at: audioRoot, withIntermediateDirectories: true,
                attributes: [.protectionKey: Self.protectionClass]
            )
        } catch {
            configuration.trace("transcript_library_audio_dir_failed", [
                "id": id.uuidString,
                "error": String(error.localizedDescription.prefix(200)),
            ])
            throw TranscriptLibraryError.writeFailed
        }
        let baseName = url.lastPathComponent
        var destination = audioRoot.appendingPathComponent("\(id.uuidString)-\(baseName)")
        if FileManager.default.fileExists(atPath: destination.path) {
            destination = audioRoot.appendingPathComponent("\(id.uuidString)-\(UUID().uuidString)-\(baseName)")
        }
        do {
            try FileManager.default.copyItem(at: url, to: destination)
            try? FileManager.default.setAttributes(
                [.protectionKey: Self.protectionClass], ofItemAtPath: destination.path
            )
        } catch {
            try? FileManager.default.removeItem(at: destination)
            configuration.trace("transcript_library_audio_copy_failed", [
                "id": id.uuidString,
                "error": String(error.localizedDescription.prefix(200)),
            ])
            throw TranscriptLibraryError.writeFailed
        }
        return ("\(configuration.audioDirectoryName)/\(destination.lastPathComponent)", destination)
    }
}
