#if os(iOS)
import FileProvider
import UniformTypeIdentifiers

public final class FileProviderItem: NSObject, NSFileProviderItem {
    public let relativePath: String
    public let isDirectory: Bool
    public let fileSize: Int?
    public let modificationDate: Date?
    private let rootName: String

    public init(
        relativePath: String, isDirectory: Bool, fileSize: Int?, modificationDate: Date?, rootName: String
    ) {
        self.rootName = rootName
        self.relativePath = relativePath
        self.isDirectory = isDirectory
        self.fileSize = fileSize
        self.modificationDate = modificationDate
    }

    public var itemIdentifier: NSFileProviderItemIdentifier {
        relativePath.isEmpty
            ? .rootContainer
            : NSFileProviderItemIdentifier(FileProviderContainment.encode(relativePath: relativePath))
    }

    public var parentItemIdentifier: NSFileProviderItemIdentifier {
        let parent = (relativePath as NSString).deletingLastPathComponent
        return parent.isEmpty
            ? .rootContainer
            : NSFileProviderItemIdentifier(FileProviderContainment.encode(relativePath: parent))
    }

    public var filename: String {
        relativePath.isEmpty ? rootName : (relativePath as NSString).lastPathComponent
    }

    public var typeIdentifier: String {
        isDirectory
            ? UTType.folder.identifier
            : (UTType(filenameExtension: (filename as NSString).pathExtension)?.identifier ?? UTType.data.identifier)
    }

    public var capabilities: NSFileProviderItemCapabilities {
        relativePath.isEmpty
            ? [.allowsReading, .allowsContentEnumerating]
            : [.allowsReading, .allowsWriting, .allowsDeleting, .allowsRenaming, .allowsContentEnumerating, .allowsReparenting]
    }

    public var documentSize: NSNumber? { fileSize.map { NSNumber(value: $0) } }

    public var contentModificationDate: Date? { modificationDate }

    public var creationDate: Date? { modificationDate }
}
#endif
