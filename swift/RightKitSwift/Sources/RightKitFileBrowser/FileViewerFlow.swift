import Foundation

/// Something the person did in the viewer, or the answer to a `FileViewerStep`.
public enum FileViewerEvent: Sendable {
    case onAppear
    case refresh
    case cacheRead(Result<FileContentPayload?, FilePreviewError>)
    case fileRead(Result<FileContentResponse, FilePreviewError>)
    case revisionsListed(Result<[CachedFileRevision], FilePreviewError>)
    case contentChanged(String)
    case saveTapped
    case saveAndExitTapped
    @available(*, deprecated, message: "Use writtenContent(sent:_:) so text typed during the write stays unsaved.")
    case written(Result<FileWriteResponse, FilePreviewError>)
    /// The answer to a write, with the text that was sent. Use this instead of `written`.
    case writtenContent(sent: String, Result<FileWriteResponse, FilePreviewError>)
    case cancelEditingTapped
    case setEditing(Bool)
    case toggleDiff(Bool)
    case restoreRevision(CachedFileRevision)
    case reloadAfterConflictTapped
    case overwriteAnywayTapped
    case dismissConflictTapped
    case clearError
}

/// Work an event asks for. The steps of one event may run at the same time.
public enum FileViewerStep: Sendable {
    case readCache(rootPath: String, path: String)
    case readFile(rootPath: String, path: String)
    case listRevisions(path: String)
    case write(rootPath: String, request: FileWriteRequest)
    /// Cache a freshly read file and list its revisions.
    case recordLoaded(rootPath: String, payload: FileContentPayload)
    /// Keep a saved file as a revision and list the revisions.
    case recordSaved(path: String, etag: String, content: String)

    /// Do the storage work and report the answer.
    public func run(
        on fileSystem: any FilePreviewFileSystem, revisionCache: SaveRevisionCache
    ) async -> FileViewerEvent {
        switch self {
        case let .readCache(rootPath, path):
            let result = await filePreviewResult {
                try await fileSystem.loadLatestFileChunkCache(rootPath: rootPath, path: path)
            }
            return .cacheRead(result)
        case let .readFile(rootPath, path):
            let result = await filePreviewResult {
                try await fileSystem.readFile(
                    rootPath: rootPath, path: path, fromLine: 1, maxBytes: FilePreviewLimits.fileBytes)
            }
            return .fileRead(result)
        case let .listRevisions(path):
            let result = await filePreviewResult {
                try await fileSystem.listRevisions(path: path, limit: FilePreviewLimits.revisions)
            }
            return .revisionsListed(result)
        case let .write(rootPath, request):
            let result = await filePreviewResult {
                try await fileSystem.writeFile(rootPath: rootPath, request: request)
            }
            return .writtenContent(sent: request.content, result)
        case let .recordLoaded(rootPath, payload):
            return .revisionsListed(
                await fileSystem.recordLoaded(rootPath: rootPath, payload: payload, revisionCache: revisionCache))
        case let .recordSaved(path, etag, content):
            return .revisionsListed(
                await fileSystem.recordSaved(path: path, etag: etag, content: content, revisionCache: revisionCache))
        }
    }
}

extension FileViewerDocument {
    /// Apply one event and return the work it asks for.
    /// - Parameters:
    ///   - rootPath: the root the open file is read from and written to.
    ///   - keptCache: words a refresh error when cached content stays on screen.
    public mutating func handle(
        _ event: FileViewerEvent, rootPath: String, keptCache: (String) -> String
    ) -> [FileViewerStep] {
        switch event {
        case .onAppear:
            return refreshSteps(rootPath: rootPath) + [.listRevisions(path: filePath)]
        case .refresh:
            return refreshSteps(rootPath: rootPath)
        case let .cacheRead(.success(payload)):
            if let payload { showCached(payload) }
        case .cacheRead(.failure):
            // The file read that runs beside this reports the error.
            break
        case let .fileRead(.success(response)):
            loaded(response.data)
            return [.recordLoaded(rootPath: rootPath, payload: response.data)]
        case let .fileRead(.failure(error)):
            loadFailed(error, keptCache: keptCache)
        case let .revisionsListed(.success(revisions)):
            received(revisions: revisions)
        case let .revisionsListed(.failure(error)):
            revisionsFailed(error)
        case let .contentChanged(updated):
            content = updated
        case .saveTapped:
            return writeSteps(beginSave(andExit: false), rootPath: rootPath)
        case .saveAndExitTapped:
            return writeSteps(beginSave(andExit: true), rootPath: rootPath)
        case let .written(.success(response)):
            saved(etag: response.data.etag)
            return [.recordSaved(path: filePath, etag: etag, content: content)]
        case let .written(.failure(error)):
            saveFailed(error)
        case let .writtenContent(sent, .success(response)):
            saved(etag: response.data.etag, content: sent)
            return [.recordSaved(path: filePath, etag: etag, content: sent)]
        case let .writtenContent(_, .failure(error)):
            saveFailed(error)
        case .cancelEditingTapped:
            cancelEditing()
        case let .setEditing(editing):
            setEditing(editing)
        case let .toggleDiff(show):
            setShowDiff(show)
        case let .restoreRevision(revision):
            restore(revision)
        case .reloadAfterConflictTapped:
            discardForReload()
            return refreshSteps(rootPath: rootPath)
        case .overwriteAnywayTapped:
            return writeSteps(beginOverwrite(), rootPath: rootPath)
        case .dismissConflictTapped:
            conflict = nil
        case .clearError:
            errorMessage = nil
        }
        return []
    }

    private mutating func refreshSteps(rootPath: String) -> [FileViewerStep] {
        beginRefresh()
        return [.readCache(rootPath: rootPath, path: filePath), .readFile(rootPath: rootPath, path: filePath)]
    }

    private func writeSteps(_ request: FileWriteRequest?, rootPath: String) -> [FileViewerStep] {
        guard let request else { return [] }
        return [.write(rootPath: rootPath, request: request)]
    }
}
