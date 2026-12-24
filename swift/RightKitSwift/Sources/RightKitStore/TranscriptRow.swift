import Foundation

/// Which device a transcript came from. Raw values are persisted in source filters.
public enum TranscriptDeviceSource: String, Sendable {
    case iPhone
    case watch = "Watch"
    case mac = "Mac"

    /// The devices a source filter offers, in order. Watch is left out where no Watch can pair.
    public static func filterChoices(watchSupported: Bool) -> [TranscriptDeviceSource] {
        watchSupported ? [.iPhone, .watch, .mac] : [.iPhone, .mac]
    }

    /// Reads a stored source string; anything unknown is this phone.
    public init(storedValue: String) {
        switch storedValue.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "watch": self = .watch
        case "mac", "macos", "desktop": self = .mac
        default: self = .iPhone
        }
    }
}

/// One row of the visible history. A row mirrored from the desktop is read-only.
public struct TranscriptRow: Identifiable, Equatable, Sendable, TranscriptHistoryItem {
    public let id: UUID
    public let text: String
    public let createdAt: Date
    public let source: TranscriptDeviceSource
    /// The engine tag stored with the record, if any.
    public let engine: String?

    public var isReadOnly: Bool { source == .mac }

    public init(
        id: UUID = UUID(), text: String, createdAt: Date,
        source: TranscriptDeviceSource = .iPhone, engine: String? = nil
    ) {
        self.id = id
        self.text = text
        self.createdAt = createdAt
        self.source = source
        self.engine = engine
    }

    public init(_ record: LibraryTranscript) {
        self.init(
            id: record.id, text: record.text, createdAt: record.createdAt,
            source: TranscriptDeviceSource(storedValue: record.source), engine: record.metadata["engine"])
    }
}

/// What became of a request to delete rows.
public enum TranscriptRemoval: Equatable, Sendable {
    case nothing
    case removed(Int)
    /// The ledger could not record every deletion, so the host keeps its rows and reloads.
    case failed(requested: Int, persisted: Int)
}

public extension TranscriptHistory {
    /// Cancels any reload in flight, deletes, and reports whether every deletion was recorded.
    func remove(_ ids: Set<UUID>, onHydrating: (Bool) -> Void) -> TranscriptRemoval {
        guard !ids.isEmpty else { return .nothing }
        invalidate(onHydrating: onHydrating)
        let persisted = delete(ids)
        guard persisted == ids.count else { return .failed(requested: ids.count, persisted: persisted) }
        return .removed(persisted)
    }
}
