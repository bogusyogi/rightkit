import Foundation
import RightKitStore

/// Reads a picked document and files its text in the library.
public enum DocumentImport {
    /// Throws ``DocumentTextError`` for an unsupported type or a document with no readable text.
    @discardableResult
    public static func importDocument(
        from url: URL,
        id: UUID = UUID(),
        source: String = "document_import",
        metadata: [String: String] = [:],
        into library: TranscriptFileLibrary,
        extract: (URL) async throws -> String = { try await DocumentTextExtractor.extractText(from: $0) }
    ) async throws -> LibraryTranscript {
        let text = try await extract(url)
        guard !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { throw DocumentTextError.noText }
        return try library.upsert(
            id: id,
            text: text,
            rawText: text,
            source: source,
            metadata: metadata.merging(["importState": "completed"]) { current, _ in current }
        )
    }
}

public extension PendingImportProcessor {
    /// Starts processing the share queue without waiting for it.
    nonisolated func processPendingInBackground(into library: TranscriptFileLibrary) {
        Task.detached(priority: .userInitiated) {
            await self.processPending(into: library)
        }
    }
}
