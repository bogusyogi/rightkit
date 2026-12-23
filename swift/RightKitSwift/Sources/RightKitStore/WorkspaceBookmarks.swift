import Foundation
import RightKitFS

public struct WorkspaceBookmark: Codable, Equatable, Identifiable, Sendable {
    public let root: String
    public var name: String
    public var lastUsed: Date

    public var id: String { root }

    public init(root: String, name: String = "", lastUsed: Date = Date()) {
        self.root = Self.normalizeRoot(root)
        self.name = name.trimmingCharacters(in: .whitespacesAndNewlines)
        self.lastUsed = lastUsed
    }

    public var displayName: String {
        if !name.isEmpty { return name }
        if let component = root.split(separator: "/").last, !component.isEmpty {
            return String(component)
        }
        return root
    }

    public static func normalizeRoot(_ raw: String) -> String {
        var value = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        while value.count > 1 && value.hasSuffix("/") { value.removeLast() }
        return value
    }

    /// Normalised roots in their given order, without blanks, repeats or ones already bookmarked.
    public static func unremembered(_ roots: [String], in bookmarks: [WorkspaceBookmark]) -> [String] {
        var seen = Set<String>()
        let remembered = Set(bookmarks.map(\.root))
        return roots.compactMap { raw in
            let root = normalizeRoot(raw)
            guard !root.isEmpty, !remembered.contains(root), seen.insert(root).inserted else { return nil }
            return root
        }
    }
}

/// A title and workspace root for a new session; a blank title takes the host's default.
public struct WorkspaceSessionDraft: Equatable, Sendable {
    public let title: String
    public let workspaceRoot: String

    public init?(title: String, workspaceRoot: String, defaultTitle: String) {
        let root = WorkspaceBookmark.normalizeRoot(workspaceRoot)
        guard !root.isEmpty else { return nil }
        let trimmedTitle = title.trimmingCharacters(in: .whitespacesAndNewlines)
        self.title = trimmedTitle.isEmpty ? defaultTitle : trimmedTitle
        self.workspaceRoot = root
    }
}

/// Recent and current workspaces, stored as files under the host's root with a `UserDefaults` fallback.
@MainActor
public final class WorkspaceBookmarkStore {
    static let bookmarksFile = "WorkspaceHistory/bookmarks.json"
    static let currentFile = "WorkspaceHistory/current.json"

    private let root: RightKitAppRoot?
    private let legacyDefaults: UserDefaults
    private let bookmarksKey: String
    private let currentKey: String
    private let maxEntries: Int

    public init(
        root: RightKitAppRoot?,
        legacyDefaults: UserDefaults = .standard,
        bookmarksKey: String,
        currentKey: String,
        maxEntries: Int = 10
    ) {
        self.root = root
        self.legacyDefaults = legacyDefaults
        self.bookmarksKey = bookmarksKey
        self.currentKey = currentKey
        self.maxEntries = max(1, maxEntries)
        migrateLegacyDefaults()
    }

    private func migrateLegacyDefaults() {
        guard let root else { return }
        for (key, file) in [(bookmarksKey, Self.bookmarksFile), (currentKey, Self.currentFile)] {
            let target = try? root.path(file)
            guard let data = legacyDefaults.data(forKey: key),
                  !(target.map { FileManager.default.fileExists(atPath: $0.path) } ?? false) else { continue }
            do { try root.atomicWrite(data, to: file) } catch { continue }
            guard let written = try? root.path(file), (try? Data(contentsOf: written)) == data else { continue }
            legacyDefaults.removeObject(forKey: key)
        }
    }

    private func stored(_ file: String, legacyKey: String) -> Data? {
        if let data = legacyDefaults.data(forKey: legacyKey) { return data }
        guard let root, let fileURL = try? root.path(file) else { return nil }
        return try? Data(contentsOf: fileURL)
    }

    public func bookmarks() -> [WorkspaceBookmark] {
        guard let data = stored(Self.bookmarksFile, legacyKey: bookmarksKey),
              let decoded = try? JSONDecoder().decode([WorkspaceBookmark].self, from: data) else {
            return []
        }
        return decoded.sorted { $0.lastUsed > $1.lastUsed }
    }

    @discardableResult
    public func record(root: String, name: String = "") -> WorkspaceBookmark? {
        let normalized = WorkspaceBookmark.normalizeRoot(root)
        guard !normalized.isEmpty else { return nil }
        let old = bookmarks().first { $0.root == normalized }
        let trimmedName = name.trimmingCharacters(in: .whitespacesAndNewlines)
        let bookmark = WorkspaceBookmark(
            root: normalized,
            name: trimmedName.isEmpty ? (old?.name ?? "") : trimmedName,
            lastUsed: Date()
        )
        let remainder = bookmarks().filter { $0.root != normalized }
        persist(Array(([bookmark] + remainder).prefix(maxEntries)))
        return bookmark
    }

    public func remove(root: String) {
        let normalized = WorkspaceBookmark.normalizeRoot(root)
        persist(bookmarks().filter { $0.root != normalized })
        if current()?.root == normalized { setCurrent(nil) }
    }

    public func remove(_ bookmark: WorkspaceBookmark) {
        remove(root: bookmark.root)
    }

    public func clear() {
        removeFile(Self.bookmarksFile)
        removeFile(Self.currentFile)
        legacyDefaults.removeObject(forKey: bookmarksKey)
        legacyDefaults.removeObject(forKey: currentKey)
    }

    private func removeFile(_ file: String) {
        guard let root, let fileURL = try? root.path(file) else { return }
        try? FileManager.default.removeItem(at: fileURL)
    }

    public func current() -> WorkspaceBookmark? {
        guard let data = stored(Self.currentFile, legacyKey: currentKey) else { return nil }
        guard let bookmark = try? JSONDecoder().decode(WorkspaceBookmark.self, from: data),
              !bookmark.root.isEmpty else { return nil }
        return bookmark
    }

    public func setCurrent(_ bookmark: WorkspaceBookmark?) {
        guard let bookmark, !bookmark.root.isEmpty,
              let data = try? JSONEncoder().encode(bookmark) else {
            removeFile(Self.currentFile)
            legacyDefaults.removeObject(forKey: currentKey)
            return
        }
        write(data, file: Self.currentFile, legacyKey: currentKey)
    }

    @discardableResult
    public func setCurrent(root: String, name: String = "") -> WorkspaceBookmark? {
        guard let bookmark = record(root: root, name: name) else { return nil }
        setCurrent(bookmark)
        return bookmark
    }

    /// The root a blank field starts with: the current one, else the first offered, else blank.
    public func startingRoot(among roots: [String] = []) -> String {
        current()?.root ?? roots.first ?? ""
    }

    public func entries() -> [WorkspaceBookmark] { bookmarks() }

    @discardableResult
    public func touch(root: String, name: String = "") -> WorkspaceBookmark? {
        record(root: root, name: name)
    }

    private func persist(_ bookmarks: [WorkspaceBookmark]) {
        guard let data = try? JSONEncoder().encode(bookmarks) else { return }
        write(data, file: Self.bookmarksFile, legacyKey: bookmarksKey)
    }

    private func write(_ data: Data, file: String, legacyKey: String) {
        if let root, (try? root.atomicWrite(data, to: file)) != nil {
            legacyDefaults.removeObject(forKey: legacyKey)
        } else {
            legacyDefaults.set(data, forKey: legacyKey)
        }
    }
}
