import Foundation

/// Something the person did in the browser, or the answer to a `FileBrowserStep`.
public enum FileBrowserEvent: Sendable {
    /// List the current directory again, also when the browser first appears.
    case refresh
    case loadTree(path: String, cursor: Int?)
    case treeCacheRead(path: String, response: FileTreeResponse?)
    case treeListed(path: String, cursor: Int?, Result<FileTreeResponse, FilePreviewError>)
    case loadNextTreePage
    case goToParentDirectory
    case entryTapped(FileTreeEntry)
    case searchQueryChanged(String)
    case runSearch
    case searched(cursor: Int?, Result<FileSearchResponse, FilePreviewError>)
    case loadMoreSearch
    case searchMatchTapped(FileSearchMatch)
    case openFromReference(String)
    case referenceResolved(Result<FileResolveResponse, FilePreviewError>)
    case clearError
}

/// A file the host should open in its viewer.
public struct FileOpenRequest: Equatable, Sendable {
    public let threadId: String
    public let rootPath: String
    public let filePath: String
    public let focusLine: Int?

    public init(threadId: String, rootPath: String, filePath: String, focusLine: Int?) {
        self.threadId = threadId
        self.rootPath = rootPath
        self.filePath = filePath
        self.focusLine = focusLine
    }
}

/// Work an event asks for. The steps of one event may run at the same time.
public enum FileBrowserStep: Sendable {
    case readTreeCache(rootPath: String, path: String)
    case listDirectory(rootPath: String, path: String, cursor: Int?)
    /// A newer cache write replaces one that is still running.
    case saveTreeCache(rootPath: String, path: String, response: FileTreeResponse)
    case search(rootPath: String, query: String, cursor: Int?)
    case resolveReference(rootPath: String, reference: String)
    /// The host presents this; `run` does nothing with it.
    case openFile(FileOpenRequest)

    /// Whether this step cancels an earlier one of its kind that is still running.
    public var replacesRunning: Bool {
        if case .saveTreeCache = self { return true }
        return false
    }

    /// Do the storage work. Nil when there is nothing to report back: a cache write, or `openFile`.
    public func run(on fileSystem: any FilePreviewFileSystem) async -> FileBrowserEvent? {
        switch self {
        case let .readTreeCache(rootPath, path):
            // An unreadable cache is the same as no cache: the listing runs beside this.
            let cached = try? await fileSystem.loadTreeCache(rootPath: rootPath, path: path)
            return .treeCacheRead(path: path, response: cached)
        case let .listDirectory(rootPath, path, cursor):
            let result = await filePreviewResult {
                try await fileSystem.listDirectory(
                    rootPath: rootPath, path: path, cursor: cursor, limit: FilePreviewLimits.treePage)
            }
            return .treeListed(path: path, cursor: cursor, result)
        case let .saveTreeCache(rootPath, path, response):
            // The listing is already on screen; a failed cache write costs only the next instant view.
            try? await fileSystem.saveTreeCache(rootPath: rootPath, path: path, response: response)
            return nil
        case let .search(rootPath, query, cursor):
            let result = await filePreviewResult {
                try await fileSystem.search(
                    rootPath: rootPath, query: query, cursor: cursor, limit: FilePreviewLimits.searchPage)
            }
            return .searched(cursor: cursor, result)
        case let .resolveReference(rootPath, reference):
            let result = await filePreviewResult {
                try await fileSystem.resolveReference(rootPath: rootPath, reference: reference)
            }
            return .referenceResolved(result)
        case .openFile:
            return nil
        }
    }
}

extension FileBrowserListing {
    /// Apply one event and return the work it asks for.
    /// - Parameter unresolvedReference: the error shown when a file reference points at nothing.
    public mutating func handle(_ event: FileBrowserEvent, unresolvedReference: String) -> [FileBrowserStep] {
        switch event {
        case .refresh:
            return listTree(path: currentPath, cursor: nil)
        case let .loadTree(path, cursor):
            return listTree(path: path, cursor: cursor)
        case let .treeCacheRead(path, response):
            showCachedTree(path: path, response: response)
        case let .treeListed(path, cursor, .success(response)):
            treeLoaded(path: path, cursor: cursor, response: response)
            // Only the first page is cached.
            guard cursor == nil else { return [] }
            return [.saveTreeCache(rootPath: effectiveRootPath, path: path, response: response)]
        case let .treeListed(_, _, .failure(error)):
            treeFailed(error)
        case .loadNextTreePage:
            guard let cursor = treeNextCursor else { return [] }
            return listTree(path: currentPath, cursor: cursor)
        case .goToParentDirectory:
            guard let parent = parentDirectory else { return [] }
            return listTree(path: parent, cursor: nil)
        case let .entryTapped(entry):
            if entry.isDirectory {
                return listTree(path: entry.path, cursor: nil)
            }
            return open(entry.path, focusLine: nil)
        case let .searchQueryChanged(query):
            setSearchQuery(query)
        case .runSearch:
            guard let query = beginSearch() else { return [] }
            return [.search(rootPath: effectiveRootPath, query: query, cursor: nil)]
        case let .searched(cursor, .success(response)):
            searchLoaded(cursor: cursor, response: response)
        case let .searched(_, .failure(error)):
            searchFailed(error)
        case .loadMoreSearch:
            guard let next = beginNextSearchPage() else { return [] }
            return [.search(rootPath: effectiveRootPath, query: next.query, cursor: next.cursor)]
        case let .searchMatchTapped(match):
            return open(match.path, focusLine: match.line)
        case let .openFromReference(reference):
            guard activeThread != nil else { return [] }
            return [.resolveReference(rootPath: effectiveRootPath, reference: reference)]
        case let .referenceResolved(.success(response)):
            guard response.data.resolved, let path = response.data.path, activeThread != nil else {
                errorMessage = unresolvedReference
                return []
            }
            return open(path, focusLine: response.data.line)
        case let .referenceResolved(.failure(error)):
            errorMessage = error.localizedDescription
        case .clearError:
            errorMessage = nil
        }
        return []
    }

    private mutating func listTree(path: String, cursor: Int?) -> [FileBrowserStep] {
        guard activeThread != nil else { return [] }
        beginTreeLoad(path: path, cursor: cursor)
        let rootPath = effectiveRootPath
        let listing = FileBrowserStep.listDirectory(rootPath: rootPath, path: path, cursor: cursor)
        // A first page shows the cached copy while the directory is read.
        guard cursor == nil else { return [listing] }
        return [.readTreeCache(rootPath: rootPath, path: path), listing]
    }

    private func open(_ filePath: String, focusLine: Int?) -> [FileBrowserStep] {
        guard let threadId = activeThread?.threadId else { return [] }
        return [
            .openFile(
                FileOpenRequest(
                    threadId: threadId, rootPath: effectiveRootPath, filePath: filePath, focusLine: focusLine))
        ]
    }
}

/// A listing that also shows one file at a time.
public protocol FileBrowserViewing: FileBrowserListing {
    associatedtype Viewer
    var viewer: Viewer? { get set }
    static func makeViewer(for request: FileOpenRequest) -> Viewer
}

extension FileBrowserViewing {
    /// Switching threads also closes the file shown for the previous one.
    public mutating func switchThread(to thread: FilePreviewThread?) {
        reset(to: thread)
        viewer = nil
    }

    /// Apply one event, show the file it opens, and return the rest of the work it asks for.
    public mutating func work(for event: FileBrowserEvent, unresolvedReference: String) -> [FileBrowserStep] {
        var steps: [FileBrowserStep] = []
        for step in handle(event, unresolvedReference: unresolvedReference) {
            if case .openFile(let request) = step {
                viewer = Self.makeViewer(for: request)
            } else {
                steps.append(step)
            }
        }
        return steps
    }
}

extension FileBrowserListing {
    /// The starting state of a browser over one folder, shown from its root.
    public mutating func showRoot(_ rootPath: String, threadId: String) {
        activeThread = FilePreviewThread(threadId: threadId, cwd: rootPath)
        currentPath = rootPath
    }
}
