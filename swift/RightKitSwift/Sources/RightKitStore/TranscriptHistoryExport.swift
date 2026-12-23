import Foundation

public enum TranscriptExportError: Error, Equatable, Sendable {
    case noRecords
    case unableToEncode
    case unableToWrite
}

public extension TranscriptFileLibrary {
    /// Writes the records as a ZIP with a unique name into `directory`, protected until first unlock.
    func writeZIP(
        _ records: [LibraryTranscript], filenamePrefix: String,
        directory: URL = FileManager.default.temporaryDirectory
    ) throws -> URL {
        guard !records.isEmpty else { throw TranscriptExportError.noRecords }
        let data: Data
        do { data = try exportZIP(records) } catch { throw TranscriptExportError.unableToEncode }
        let url = directory.appendingPathComponent("\(filenamePrefix)-\(UUID().uuidString).zip")
        do {
            try data.write(to: url, options: [.atomic, .completeFileProtectionUnlessOpen])
        } catch {
            throw TranscriptExportError.unableToWrite
        }
        return url
    }

    /// The same for the records with these IDs, off the caller's actor. Nil when nothing was written.
    func exportZIPFile(ids: Set<UUID>, filenamePrefix: String) async -> URL? {
        await Task.detached(priority: .userInitiated) {
            try? self.writeZIP(self.all().filter { ids.contains($0.id) }, filenamePrefix: filenamePrefix)
        }.value
    }
}

/// Waits for typing to pause before a search is applied. A cleared field applies at once.
public enum SearchDebounce {
    /// Nil when the task was cancelled because the query changed again.
    public static func settled(_ query: String, delay: UInt64 = 200_000_000) async -> String? {
        if !query.isEmpty {
            try? await Task.sleep(nanoseconds: delay)
            guard !Task.isCancelled else { return nil }
        }
        return query
    }
}

public extension TranscriptDeletionRequest {
    /// Where the request came from, for traces.
    var traceSource: String {
        switch self {
        case .all: "history_delete_all"
        case .selected: "history_selection"
        case .single: "history_row"
        }
    }
}
