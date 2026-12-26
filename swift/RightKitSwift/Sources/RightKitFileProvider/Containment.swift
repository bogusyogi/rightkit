#if canImport(FileProvider)
import FileProvider
import Foundation

/// Identifiers and containment for a File Provider that presents one folder. An item identifier is the
/// percent-encoded path below that folder. Unlike `RightKitContainedRoot`, `resolve` returns the path as
/// presented (not the real path), so it compares with the URLs the system hands back.
public struct FileProviderContainment {
    public enum Failure: Error {
        case escapesWorkspaceRoot
        case notFound
    }

    private let root: () -> URL?

    public init(root: @escaping () -> URL?) {
        self.root = root
    }

    public static func encode(relativePath: String) -> String {
        relativePath.addingPercentEncoding(withAllowedCharacters: .alphanumerics) ?? relativePath
    }

    public static func decode(identifier: String) -> String {
        identifier.removingPercentEncoding ?? identifier
    }

    public func resolve(relativePath: String) throws -> URL {
        guard let root = root() else { throw Failure.notFound }
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)

        let components = relativePath.split(separator: "/")
        if components.contains(where: { $0 == ".." || $0 == "." }) {
            throw Failure.escapesWorkspaceRoot
        }

        let candidate = components.reduce(root) { partial, component in
            partial.appendingPathComponent(String(component))
        }

        let canonicalRoot = root.resolvingSymlinksInPath().standardizedFileURL
        let canonicalCandidate = candidate.resolvingSymlinksInPath().standardizedFileURL
        guard canonicalCandidate.path == canonicalRoot.path
            || canonicalCandidate.path.hasPrefix(canonicalRoot.path + "/")
        else {
            throw Failure.escapesWorkspaceRoot
        }

        return candidate
    }

    public static func relativePath(for identifier: NSFileProviderItemIdentifier) -> String {
        identifier == .rootContainer ? "" : decode(identifier: identifier.rawValue)
    }

    public func identifier(for url: URL) -> NSFileProviderItemIdentifier? {
        guard let root = root() else { return nil }
        let rootPath = root.resolvingSymlinksInPath().standardizedFileURL.path
        let candidatePath = url.resolvingSymlinksInPath().standardizedFileURL.path
        guard candidatePath == rootPath || candidatePath.hasPrefix(rootPath + "/") else { return nil }
        if candidatePath == rootPath { return .rootContainer }
        let relativePath = String(candidatePath.dropFirst(rootPath.count + 1))
        return NSFileProviderItemIdentifier(Self.encode(relativePath: relativePath))
    }
}
#endif
