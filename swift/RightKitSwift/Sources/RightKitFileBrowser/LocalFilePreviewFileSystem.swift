import CryptoKit
import Foundation
import os

public protocol FilePreviewFileSystem: Sendable {
    func loadTreeCache(rootPath: String, path: String) async throws -> FileTreeResponse?
    func saveTreeCache(rootPath: String, path: String, response: FileTreeResponse) async throws

    func listDirectory(
        rootPath: String,
        path: String,
        cursor: Int?,
        limit: Int
    ) async throws -> FileTreeResponse

    func search(
        rootPath: String,
        query: String,
        cursor: Int?,
        limit: Int
    ) async throws -> FileSearchResponse

    func resolveReference(rootPath: String, reference: String) async throws -> FileResolveResponse

    func readFile(
        rootPath: String,
        path: String,
        fromLine: Int,
        maxBytes: Int
    ) async throws -> FileContentResponse

    func writeFile(rootPath: String, request: FileWriteRequest) async throws -> FileWriteResponse

    func loadLatestFileChunkCache(rootPath: String, path: String) async throws -> FileContentPayload?
    func saveFileChunkCache(rootPath: String, payload: FileContentPayload) async throws

    func saveRevision(path: String, etag: String, content: String) async throws
    func listRevisions(path: String, limit: Int) async throws -> [CachedFileRevision]
}

public actor LocalFilePreviewFileSystem: FilePreviewFileSystem {
    private var treeCache: [String: FileTreeResponse] = [:]
    private var latestCache: [String: FileContentPayload] = [:]
    private var revisions: [String: [CachedFileRevision]] = [:]
    private let persistenceURL: URL
    private var didLoadPersistence = false

    let referenceScheme: String
    private let log: Logger

    /// - Parameters:
    ///   - storageURL: the file that keeps the tree, chunk and revision caches.
    ///   - referenceScheme: the URL scheme of file references, `<scheme>://open?ref=`.
    ///   - logSubsystem: the subsystem that cache write failures are logged under.
    public init(
        storageURL: URL,
        referenceScheme: String = "file-ref",
        logSubsystem: String = "RightKit"
    ) {
        persistenceURL = storageURL
        self.referenceScheme = referenceScheme.lowercased()
        log = Logger(subsystem: logSubsystem, category: "file-preview")
    }

    /// Where a host keeps `file`: under its folder in Application Support, or in the temporary directory when
    /// there is none.
    public static func cacheURL(appFolder: String, file: String) -> URL {
        let support = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
            ?? FileManager.default.temporaryDirectory
        return support
            .appendingPathComponent(appFolder, isDirectory: true)
            .appendingPathComponent("FilePreview", isDirectory: true)
            .appendingPathComponent(file, isDirectory: false)
    }

    private struct Snapshot: Codable {
        var treeCache: [String: FileTreeResponse]
        var latestCache: [String: FileContentPayload]
        var revisions: [String: [CachedFileRevision]]
    }

    public func loadTreeCache(rootPath: String, path: String) async throws -> FileTreeResponse? {
        loadPersistenceIfNeeded()
        return treeCache[Self.cacheKey(rootPath: rootPath, path: path)]
    }

    public func saveTreeCache(rootPath: String, path: String, response: FileTreeResponse) async throws {
        loadPersistenceIfNeeded()
        treeCache[Self.cacheKey(rootPath: rootPath, path: path)] = response
        if treeCache.count > 500 {
            treeCache.removeValue(forKey: treeCache.keys.sorted().first ?? "")
        }
        persist()
    }

    public func search(
        rootPath: String,
        query: String,
        cursor: Int?,
        limit: Int
    ) async throws -> FileSearchResponse {
        let root = try validatedRoot(rootPath)
        let needle = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !needle.isEmpty else {
            return FileSearchResponse(data: [], nextCursor: nil, hasMore: false, total: 0)
        }

        let normalizedNeedle = needle.localizedLowercase
        var matches = try collectSearchMatches(root: root, normalizedNeedle: normalizedNeedle)

        matches.sort {
            if $0.path != $1.path { return $0.path.localizedStandardCompare($1.path) == .orderedAscending }
            return $0.line < $1.line
        }
        let normalizedLimit = max(1, min(limit, 200))
        let offset = max(0, min(cursor ?? 0, matches.count))
        let page = Array(matches.dropFirst(offset).prefix(normalizedLimit))
        let nextOffset = offset + page.count
        return FileSearchResponse(
            data: page,
            nextCursor: nextOffset < matches.count ? nextOffset : nil,
            hasMore: nextOffset < matches.count,
            total: matches.count
        )
    }

    public func writeFile(rootPath: String, request: FileWriteRequest) async throws -> FileWriteResponse {
        let root = try validatedRoot(rootPath)
        let file = try resolve(request.path, beneath: root)
        let values = try file.resourceValues(forKeys: [.isRegularFileKey, .fileSizeKey])
        guard values.isRegularFile == true else { throw FilePreviewError.fileExpected }
        let existingData = try Data(contentsOf: file, options: .mappedIfSafe)
        let actual = Self.etag(existingData)
        if let expected = request.expectedEtag, !expected.isEmpty, expected != actual {
            throw FilePreviewError.staleRevision(expected: expected, actual: actual)
        }
        let data = Data(request.content.utf8)
        guard data.count <= FilePreviewLimits.fileBytes else {
            throw FilePreviewError.fileTooLarge(limit: FilePreviewLimits.fileBytes)
        }
        do {
            try data.write(to: file, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
        } catch {
            throw FilePreviewError.io("Could not save file: \(error.localizedDescription)")
        }
        let writeValues = try? file.resourceValues(forKeys: [.contentModificationDateKey])
        return FileWriteResponse(
            data: FileWritePayload(
                path: file.path,
                size: data.count,
                modifiedAt: Self.timestamp(writeValues?.contentModificationDate) ?? "",
                etag: Self.etag(data)
            )
        )
    }

    public func loadLatestFileChunkCache(rootPath: String, path: String) async throws -> FileContentPayload? {
        loadPersistenceIfNeeded()
        return latestCache[Self.cacheKey(rootPath: rootPath, path: path)]
    }

    public func saveFileChunkCache(rootPath: String, payload: FileContentPayload) async throws {
        loadPersistenceIfNeeded()
        latestCache[Self.cacheKey(rootPath: rootPath, path: payload.path)] = payload
        if latestCache.count > 2_000 {
            latestCache.removeValue(forKey: latestCache.keys.sorted().first ?? "")
        }
        persist()
    }

    public func saveRevision(path: String, etag: String, content: String) async throws {
        loadPersistenceIfNeeded()
        var values = revisions[path, default: []]
        guard !values.contains(where: { $0.etag == etag }) else { return }
        values.insert(
            CachedFileRevision(
                path: path,
                etag: etag,
                content: content,
                fetchedAtMs: Self.nowMs()
            ),
            at: 0
        )
        revisions[path] = Array(values.prefix(FilePreviewLimits.revisions))
        persist()
    }

    public func listRevisions(path: String, limit: Int) async throws -> [CachedFileRevision] {
        loadPersistenceIfNeeded()
        return Array(revisions[path, default: []].prefix(max(1, min(limit, 30))))
    }

    private func loadPersistenceIfNeeded() {
        guard !didLoadPersistence else { return }
        didLoadPersistence = true
        guard let data = try? Data(contentsOf: persistenceURL),
              let snapshot = try? JSONDecoder().decode(Snapshot.self, from: data)
        else { return }
        treeCache = snapshot.treeCache
        latestCache = snapshot.latestCache
        revisions = snapshot.revisions
    }

    private func persist() {
        let snapshot = Snapshot(treeCache: treeCache, latestCache: latestCache, revisions: revisions)
        guard let data = try? JSONEncoder().encode(snapshot) else { return }
        let parent = persistenceURL.deletingLastPathComponent()
        do {
            try FileManager.default.createDirectory(at: parent, withIntermediateDirectories: true)
            try data.write(
                to: persistenceURL,
                options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication]
            )
        } catch {
            log.error("file_preview_cache_persist_failed")
        }
    }

    func validatedRoot(_ rootPath: String) throws -> URL {
        guard !rootPath.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            throw FilePreviewError.invalidRoot
        }
        let root = URL(fileURLWithPath: rootPath).resolvingSymlinksInPath().standardizedFileURL
        var isDirectory: ObjCBool = false
        guard FileManager.default.fileExists(atPath: root.path, isDirectory: &isDirectory), isDirectory.boolValue else {
            throw FilePreviewError.invalidRoot
        }
        return root
    }

    func resolve(_ path: String, beneath root: URL) throws -> URL {
        let trimmed = path.trimmingCharacters(in: .whitespacesAndNewlines)
        let raw = trimmed.isEmpty || trimmed == "."
            ? root
            : (trimmed.hasPrefix("/")
                ? URL(fileURLWithPath: trimmed)
                : root.appendingPathComponent(trimmed))
        let candidate = raw.standardizedFileURL
        let resolved = candidate.resolvingSymlinksInPath().standardizedFileURL
        guard isContained(resolved, beneath: root) else { throw FilePreviewError.pathOutsideRoot }
        return resolved
    }

    func isContained(_ url: URL, beneath root: URL) -> Bool {
        let rootPath = root.resolvingSymlinksInPath().standardizedFileURL.path
        let path = url.resolvingSymlinksInPath().standardizedFileURL.path
        return path == rootPath || (rootPath == "/" ? path.hasPrefix("/") : path.hasPrefix(rootPath + "/"))
    }

    private static func cacheKey(rootPath: String, path: String) -> String {
        "\(rootPath)\u{0}\(path)"
    }

    static func etag(_ data: Data) -> String {
        SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
    }

    static func language(for path: String) -> String {
        switch URL(fileURLWithPath: path).pathExtension.lowercased() {
        case "swift": return "swift"
        case "js", "mjs", "cjs", "jsx": return "javascript"
        case "ts": return "typescript"
        case "tsx": return "tsx"
        case "json": return "json"
        case "yaml", "yml": return "yaml"
        case "toml": return "toml"
        case "md", "markdown", "mdx": return "markdown"
        case "sh", "bash", "zsh": return "bash"
        case "py": return "python"
        case "css", "scss": return "css"
        case "html", "htm": return "html"
        default: return "text"
        }
    }

    static func timestamp(_ date: Date?) -> String? {
        guard let date else { return nil }
        return ISO8601DateFormatter().string(from: date)
    }

    private static func nowMs() -> Int64 {
        Int64(Date().timeIntervalSince1970 * 1000)
    }
}
