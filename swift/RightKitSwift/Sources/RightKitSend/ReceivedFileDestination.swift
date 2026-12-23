import Foundation

/// Where received files are saved: a folder in the app's Documents, or a folder
/// the user chose (kept as a bookmark in UserDefaults). The file system root and
/// defaults are injected so tests never touch the real ones.
public struct ReceivedFileDestination {
    public let bookmarkKey: String
    public let writeFailedKey: String
    public let receivedFolderName: String
    public let unavailableMessage: String

    public let documents: URL
    public let defaults: UserDefaults

    public init(
        documents: URL,
        defaults: UserDefaults,
        unavailableMessage: String,
        receivedFolderName: String = "Received",
        bookmarkKey: String = "send.receivedFolderBookmark",
        writeFailedKey: String = "send.receivedFolderWriteFailed"
    ) {
        self.documents = documents
        self.defaults = defaults
        self.unavailableMessage = unavailableMessage
        self.receivedFolderName = receivedFolderName
        self.bookmarkKey = bookmarkKey
        self.writeFailedKey = writeFailedKey
    }

    public var receivedFolder: URL { documents.appendingPathComponent(receivedFolderName, isDirectory: true) }

    public enum Status: Equatable {
        case receivedFolder
        case chosen(name: String)
        /// A folder was chosen but cannot be used; files go to the Received folder.
        case unavailable
    }

    public struct Saved: Equatable {
        public let url: URL
        /// Set when a chosen folder was not used; shown to the user as is.
        public let fallbackMessage: String?
    }

    // MARK: - Settings

    public var status: Status {
        guard let data = defaults.data(forKey: bookmarkKey) else { return .receivedFolder }
        guard let resolved = resolve(data), !defaults.bool(forKey: writeFailedKey) else { return .unavailable }
        return .chosen(name: resolved.url.lastPathComponent)
    }

    /// `url` comes from the folder picker and must still be security-scoped.
    public func choose(folder url: URL) throws {
        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        defaults.set(try url.bookmarkData(), forKey: bookmarkKey)
        defaults.set(false, forKey: writeFailedKey)
    }

    public func useReceivedFolder() {
        defaults.removeObject(forKey: bookmarkKey)
        defaults.set(false, forKey: writeFailedKey)
    }

    // MARK: - Saving

    /// Copy `source` into the destination without overwriting anything. A chosen
    /// folder that cannot be resolved or written falls back to the Received
    /// folder for this file; the bookmark is left in place.
    public func save(_ source: URL, as name: String) throws -> Saved {
        var fallback: String?
        if let data = defaults.data(forKey: bookmarkKey) {
            if let resolved = resolve(data) {
                let scoped = resolved.url.startAccessingSecurityScopedResource()
                defer { if scoped { resolved.url.stopAccessingSecurityScopedResource() } }
                if resolved.stale, let fresh = try? resolved.url.bookmarkData() {
                    defaults.set(fresh, forKey: bookmarkKey)
                }
                do {
                    let saved = try copy(source, named: name, into: resolved.url)
                    defaults.set(false, forKey: writeFailedKey)
                    return Saved(url: saved, fallbackMessage: nil)
                } catch {
                    defaults.set(true, forKey: writeFailedKey)
                }
            }
            fallback = unavailableMessage
        }
        try FileManager.default.createDirectory(at: receivedFolder, withIntermediateDirectories: true)
        return Saved(url: try copy(source, named: name, into: receivedFolder), fallbackMessage: fallback)
    }

    /// "report.txt", then "report 2.txt", "report 3.txt"...
    public static func uniqueName(_ name: String, existsIn exists: (String) -> Bool) -> String {
        guard exists(name) else { return name }
        let base = (name as NSString).deletingPathExtension
        let ext = (name as NSString).pathExtension
        var index = 2
        while true {
            let candidate = ext.isEmpty ? "\(base) \(index)" : "\(base) \(index).\(ext)"
            if !exists(candidate) { return candidate }
            index += 1
        }
    }

    // MARK: - Internals

    private func copy(_ source: URL, named name: String, into folder: URL) throws -> URL {
        // The name comes from the sender: keep only its last component, and
        // never let "." or ".." address the folder itself or its parent.
        let last = (name as NSString).lastPathComponent
        let safe = ["", ".", "..", "/"].contains(last) ? "file" : last
        let unique = Self.uniqueName(safe) {
            FileManager.default.fileExists(atPath: folder.appendingPathComponent($0).path)
        }
        let destination = folder.appendingPathComponent(unique)
        try FileManager.default.copyItem(at: source, to: destination)
        return destination
    }

    private func resolve(_ data: Data) -> (url: URL, stale: Bool)? {
        var stale = false
        guard let url = try? URL(resolvingBookmarkData: data, bookmarkDataIsStale: &stale) else { return nil }
        return (url, stale)
    }
}
