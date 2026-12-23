import Foundation

/// What a file preview loads at most.
public enum FilePreviewLimits {
    /// The largest file read, searched or written.
    public static let fileBytes = 2_000_000
    /// Revisions kept and listed for one file.
    public static let revisions = 20
    public static let treePage = 200
    public static let searchPage = 50
}

public func filePreviewResult<Value>(
    _ operation: @escaping @Sendable () async throws -> Value
) async -> Result<Value, FilePreviewError> {
    do {
        return .success(try await operation())
    } catch let error as FilePreviewError {
        return .failure(error)
    } catch {
        return .failure(.io(error.localizedDescription))
    }
}

extension FilePreviewFileSystem {
    /// Keep a freshly read file in the caches and return the revisions known for it.
    public func recordLoaded(
        rootPath: String, payload: FileContentPayload, revisionCache: SaveRevisionCache
    ) async -> Result<[CachedFileRevision], FilePreviewError> {
        await revisionCache.recordObserved(path: payload.path, etag: payload.etag)
        return await filePreviewResult {
            try await saveFileChunkCache(rootPath: rootPath, payload: payload)
            try await saveRevision(path: payload.path, etag: payload.etag, content: payload.fullText)
            return try await listRevisions(path: payload.path, limit: FilePreviewLimits.revisions)
        }
    }

    /// Keep a saved file as a revision and return the revisions known for it.
    public func recordSaved(
        path: String, etag: String, content: String, revisionCache: SaveRevisionCache
    ) async -> Result<[CachedFileRevision], FilePreviewError> {
        await revisionCache.recordObserved(path: path, etag: etag)
        return await filePreviewResult {
            try await saveRevision(path: path, etag: etag, content: content)
            return try await listRevisions(path: path, limit: FilePreviewLimits.revisions)
        }
    }
}

/// The test and preview value: every read and write fails.
public struct UnimplementedFilePreviewFileSystem: FilePreviewFileSystem {
    public init() {}

    private func unavailable<T>() throws -> T {
        throw FilePreviewError.io("File preview filesystem is not configured.")
    }

    public func listDirectory(rootPath: String, path: String, cursor: Int?, limit: Int) async throws -> FileTreeResponse {
        try unavailable()
    }

    public func loadTreeCache(rootPath: String, path: String) async throws -> FileTreeResponse? { nil }
    public func saveTreeCache(rootPath: String, path: String, response: FileTreeResponse) async throws {}

    public func search(rootPath: String, query: String, cursor: Int?, limit: Int) async throws -> FileSearchResponse {
        try unavailable()
    }

    public func resolveReference(rootPath: String, reference: String) async throws -> FileResolveResponse {
        try unavailable()
    }

    public func readFile(rootPath: String, path: String, fromLine: Int, maxBytes: Int) async throws -> FileContentResponse {
        try unavailable()
    }

    public func writeFile(rootPath: String, request: FileWriteRequest) async throws -> FileWriteResponse {
        try unavailable()
    }

    public func loadLatestFileChunkCache(rootPath: String, path: String) async throws -> FileContentPayload? {
        nil
    }

    public func saveFileChunkCache(rootPath: String, payload: FileContentPayload) async throws {}
    public func saveRevision(path: String, etag: String, content: String) async throws {}

    public func listRevisions(path: String, limit: Int) async throws -> [CachedFileRevision] {
        []
    }
}
