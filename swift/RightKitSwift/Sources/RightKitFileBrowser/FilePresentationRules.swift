import Foundation

/// One step of the path from the workspace root to the current folder.
public struct FilePathCrumb: Identifiable, Equatable, Sendable {
    public let title: String
    public let fullPath: String

    public var id: String { fullPath }

    public init(title: String, fullPath: String) {
        self.title = title
        self.fullPath = fullPath
    }

    /// The root first, then one crumb per folder below it. A path outside the root gets one crumb.
    public static func trail(currentPath: String, rootPath: String) -> [FilePathCrumb] {
        let rootName = URL(fileURLWithPath: rootPath).lastPathComponent
        var crumbs = [FilePathCrumb(title: rootName.isEmpty ? rootPath : rootName, fullPath: rootPath)]

        guard currentPath != rootPath else {
            return crumbs
        }

        guard currentPath.hasPrefix(rootPath) else {
            crumbs.append(FilePathCrumb(title: URL(fileURLWithPath: currentPath).lastPathComponent, fullPath: currentPath))
            return crumbs
        }

        let relative = String(currentPath.dropFirst(rootPath.count))
            .trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        guard !relative.isEmpty else {
            return crumbs
        }

        var running = rootPath
        for part in relative.split(separator: "/").map(String.init) {
            running = (running as NSString).appendingPathComponent(part)
            crumbs.append(FilePathCrumb(title: part, fullPath: running))
        }
        return crumbs
    }
}

extension FileBrowserListing {
    /// Folders first, then by name without regard to case.
    public var sortedEntries: [FileTreeEntry] {
        entries.sorted { lhs, rhs in
            if lhs.isDirectory != rhs.isDirectory {
                return lhs.isDirectory && !rhs.isDirectory
            }
            return lhs.name.localizedCaseInsensitiveCompare(rhs.name) == .orderedAscending
        }
    }

    public var breadcrumbs: [FilePathCrumb] {
        FilePathCrumb.trail(currentPath: currentPath, rootPath: effectiveRootPath)
    }
}

extension FileViewerDocument {
    public var fileName: String? {
        filePath.split(separator: "/").last.map(String.init)
    }

    public var revisionsNewestFirst: [CachedFileRevision] {
        revisions.sorted { $0.fetchedAtMs > $1.fetchedAtMs }
    }
}

extension CachedFileRevision {
    public var fetchedAtText: String {
        let date = Date(timeIntervalSince1970: TimeInterval(fetchedAtMs) / 1000)
        return date.formatted(date: .numeric, time: .standard)
    }
}

extension FileTreeEntry {
    public var formattedSize: String? {
        size.map { ByteCountFormatter.string(fromByteCount: Int64($0), countStyle: .file) }
    }
}
