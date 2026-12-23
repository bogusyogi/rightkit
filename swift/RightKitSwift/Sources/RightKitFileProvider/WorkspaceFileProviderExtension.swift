#if os(iOS)
import FileProvider
import Foundation

/// A File Provider over one folder. The host subclasses it as its principal class and names the folder.
open class WorkspaceFileProviderExtension: NSFileProviderExtension {
    private let fileManager = FileManager.default

    /// The presented folder, read on every request.
    open var workspacesRoot: URL? { nil }
    /// The display name of the folder itself.
    open var rootName: String { "Files" }

    private var containment: FileProviderContainment {
        FileProviderContainment { self.workspacesRoot }
    }

    override public func persistentIdentifierForItem(at url: URL) -> NSFileProviderItemIdentifier? {
        containment.identifier(for: url)
    }

    override public func item(for identifier: NSFileProviderItemIdentifier) throws -> NSFileProviderItem {
        let relativePath = FileProviderContainment.relativePath(for: identifier)
        let url = try containment.resolve(relativePath: relativePath)

        if relativePath.isEmpty {
            return FileProviderItem(
                relativePath: "", isDirectory: true, fileSize: nil, modificationDate: nil, rootName: rootName
            )
        }

        var isDirectory: ObjCBool = false
        guard fileManager.fileExists(atPath: url.path, isDirectory: &isDirectory) else {
            throw FileProviderContainment.Failure.notFound
        }
        let values = try? url.resourceValues(forKeys: [.fileSizeKey, .contentModificationDateKey])
        return FileProviderItem(
            relativePath: relativePath,
            isDirectory: isDirectory.boolValue,
            fileSize: values?.fileSize,
            modificationDate: values?.contentModificationDate,
            rootName: rootName
        )
    }

    override public func urlForItem(withPersistentIdentifier identifier: NSFileProviderItemIdentifier) -> URL? {
        let relativePath = FileProviderContainment.relativePath(for: identifier)
        return try? containment.resolve(relativePath: relativePath)
    }

    override public func providePlaceholder(at url: URL, completionHandler: @escaping (Error?) -> Void) {
        guard let identifier = persistentIdentifierForItem(at: url) else {
            completionHandler(FileProviderContainment.Failure.notFound)
            return
        }
        do {
            let fileProviderItem = try item(for: identifier)
            let placeholderURL = NSFileProviderManager.placeholderURL(for: url)
            try fileManager.createDirectory(
                at: placeholderURL.deletingLastPathComponent(),
                withIntermediateDirectories: true
            )
            try NSFileProviderManager.writePlaceholder(at: placeholderURL, withMetadata: fileProviderItem)
            completionHandler(nil)
        } catch {
            completionHandler(error)
        }
    }

    override public func startProvidingItem(at url: URL, completionHandler: @escaping ((Error?) -> Void)) {
        guard let identifier = persistentIdentifierForItem(at: url) else {
            completionHandler(FileProviderContainment.Failure.notFound)
            return
        }
        let relativePath = FileProviderContainment.relativePath(for: identifier)
        do {
            _ = try containment.resolve(relativePath: relativePath)
            completionHandler(nil)
        } catch {
            completionHandler(error)
        }
    }

    override public func itemChanged(at url: URL) {
    }

    override public func stopProvidingItem(at url: URL) {
    }

    override public func enumerator(for containerItemIdentifier: NSFileProviderItemIdentifier) throws -> NSFileProviderEnumerator {
        let relativePath = FileProviderContainment.relativePath(for: containerItemIdentifier)
        _ = try containment.resolve(relativePath: relativePath)
        return FileProviderEnumerator(containment: containment, relativePath: relativePath, rootName: rootName)
    }
}
#endif
