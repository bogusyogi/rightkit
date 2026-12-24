import Foundation

/// Tree and search state for a browser over one thread's files. The host's state type holds the fields.
public protocol FileBrowserListing {
    var activeThread: FilePreviewThread? { get set }
    var currentPath: String { get set }
    var entries: [FileTreeEntry] { get set }
    var treeNextCursor: Int? { get set }
    var treeHasMore: Bool { get set }
    var isLoadingTree: Bool { get set }
    var searchQuery: String { get set }
    var searchResults: [FileSearchMatch] { get set }
    var searchNextCursor: Int? { get set }
    var searchHasMore: Bool { get set }
    var isSearching: Bool { get set }
    var errorMessage: String? { get set }
}

extension FileBrowserListing {
    public var canLoadMoreTree: Bool {
        treeHasMore && treeNextCursor != nil && !isLoadingTree
    }

    public var canLoadMoreSearch: Bool {
        searchHasMore && searchNextCursor != nil && !isSearching
    }

    public var hasSearchQuery: Bool {
        !trimmedQuery.isEmpty
    }

    public var effectiveRootPath: String {
        if let cwd = activeThread?.cwd, !cwd.isEmpty {
            return cwd
        }
        if !currentPath.isEmpty {
            return currentPath
        }
        return "."
    }

    private var trimmedQuery: String {
        searchQuery.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    /// Switch threads and drop everything listed for the previous one.
    public mutating func reset(to thread: FilePreviewThread?) {
        activeThread = thread
        errorMessage = nil
        entries = []
        searchQuery = ""
        treeNextCursor = nil
        treeHasMore = false
        clearSearchResults()
        if let cwd = thread?.cwd, !cwd.isEmpty {
            currentPath = cwd
        } else {
            currentPath = "."
        }
    }

    public mutating func beginTreeLoad(path: String, cursor: Int?) {
        if cursor == nil {
            isLoadingTree = true
            currentPath = path
        }
    }

    /// A cached page shows only while its directory is still loading.
    public mutating func showCachedTree(path: String, response: FileTreeResponse?) {
        guard path == currentPath, let response, isLoadingTree else { return }
        entries = response.data
        treeNextCursor = response.nextCursor
        treeHasMore = response.hasMore
    }

    public mutating func treeLoaded(path: String, cursor: Int?, response: FileTreeResponse) {
        errorMessage = nil
        if cursor == nil {
            currentPath = path
            entries = response.data
            isLoadingTree = false
        } else {
            entries.append(contentsOf: response.data)
        }
        treeNextCursor = response.nextCursor
        treeHasMore = response.hasMore
    }

    public mutating func treeFailed(_ error: FilePreviewError) {
        isLoadingTree = false
        errorMessage = error.localizedDescription
    }

    /// The parent to list, or nil at the thread's root.
    public var parentDirectory: String? {
        let rootPath = URL(fileURLWithPath: effectiveRootPath).standardizedFileURL.path
        let normalizedPath = currentPath.isEmpty ? rootPath : currentPath
        let parentPath = URL(fileURLWithPath: normalizedPath).deletingLastPathComponent().standardizedFileURL.path
        if parentPath == currentPath || !(parentPath == rootPath || parentPath.hasPrefix(rootPath + "/")) {
            return nil
        }
        return parentPath
    }

    public mutating func setSearchQuery(_ query: String) {
        searchQuery = query
        if trimmedQuery.isEmpty {
            clearSearchResults()
        }
    }

    /// The query to run from the first page, or nil when there is nothing to search.
    public mutating func beginSearch() -> String? {
        let trimmed = trimmedQuery
        guard !trimmed.isEmpty, activeThread != nil else {
            clearSearchResults()
            return nil
        }
        isSearching = true
        return trimmed
    }

    public mutating func beginNextSearchPage() -> (query: String, cursor: Int)? {
        guard let cursor = searchNextCursor, activeThread != nil else { return nil }
        let trimmed = trimmedQuery
        guard !trimmed.isEmpty else { return nil }
        isSearching = true
        return (trimmed, cursor)
    }

    public mutating func searchLoaded(cursor: Int?, response: FileSearchResponse) {
        isSearching = false
        errorMessage = nil
        if cursor == nil {
            searchResults = response.data
        } else {
            searchResults.append(contentsOf: response.data)
        }
        searchNextCursor = response.nextCursor
        searchHasMore = response.hasMore
    }

    public mutating func searchFailed(_ error: FilePreviewError) {
        isSearching = false
        errorMessage = error.localizedDescription
    }

    private mutating func clearSearchResults() {
        searchResults = []
        searchHasMore = false
        searchNextCursor = nil
    }
}

extension FileBrowserListing {
    public var canGoToParentDirectory: Bool { currentPath != effectiveRootPath }
    public var showsEmptyFolder: Bool { entries.isEmpty && !isLoadingTree }
    public var showsNoMatches: Bool { searchResults.isEmpty && !isSearching }
}
