#if os(iOS)
import CryptoKit
import FileProvider

public final class FileProviderEnumerator: NSObject, NSFileProviderEnumerator {
    private let containment: FileProviderContainment
    private let rootName: String
    private let relativePath: String
    private let fileManager = FileManager.default

    public init(containment: FileProviderContainment, relativePath: String, rootName: String) {
        self.containment = containment
        self.rootName = rootName
        self.relativePath = relativePath
        super.init()
    }

    public func invalidate() {
    }

    public func enumerateItems(for observer: NSFileProviderEnumerationObserver, startingAt page: NSFileProviderPage) {
        guard let items = currentItems() else {
            observer.finishEnumeratingWithError(NSFileProviderError(.noSuchItem))
            return
        }
        observer.didEnumerate(items)
        observer.finishEnumerating(upTo: nil)
    }

    private func currentItems() -> [FileProviderItem]? {
        guard let containerURL = try? containment.resolve(relativePath: relativePath) else {
            return nil
        }

        var items: [FileProviderItem] = []
        let entries = (try? fileManager.contentsOfDirectory(
            at: containerURL,
            includingPropertiesForKeys: [.isDirectoryKey, .fileSizeKey, .contentModificationDateKey],
            options: [.skipsHiddenFiles]
        )) ?? []

        for entryURL in entries {
            let childRelativePath = relativePath.isEmpty
                ? entryURL.lastPathComponent
                : "\(relativePath)/\(entryURL.lastPathComponent)"

            guard let resolvedChild = try? containment.resolve(relativePath: childRelativePath) else {
                continue
            }

            let values = try? entryURL.resourceValues(forKeys: [.isDirectoryKey, .fileSizeKey, .contentModificationDateKey])
            items.append(FileProviderItem(
                relativePath: childRelativePath,
                isDirectory: values?.isDirectory ?? resolvedChild.hasDirectoryPath,
                fileSize: values?.fileSize,
                modificationDate: values?.contentModificationDate,
                rootName: rootName
            ))
        }
        return items
    }

    private func workspaceGeneration() -> Data? {
        guard let items = currentItems() else { return nil }
        let lines = items.map { item -> String in
            let modified = item.modificationDate?.timeIntervalSinceReferenceDate ?? 0
            return "\(item.relativePath)\t\(item.isDirectory)\t\(item.fileSize ?? -1)\t\(modified)"
        }.sorted()
        return Data(SHA256.hash(data: Data(lines.joined(separator: "\n").utf8)))
    }

    public func enumerateChanges(for observer: NSFileProviderChangeObserver, from anchor: NSFileProviderSyncAnchor) {
        guard let generation = workspaceGeneration(), generation == anchor.rawValue else {
            observer.finishEnumeratingWithError(NSFileProviderError(.syncAnchorExpired))
            return
        }
        observer.finishEnumeratingChanges(upTo: anchor, moreComing: false)
    }

    public func currentSyncAnchor(completionHandler: @escaping (NSFileProviderSyncAnchor?) -> Void) {
        completionHandler(workspaceGeneration().map { NSFileProviderSyncAnchor($0) })
    }
}
#endif
