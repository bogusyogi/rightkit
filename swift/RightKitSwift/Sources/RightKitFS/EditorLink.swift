import Foundation

/// A workspace an editor link may name.
public struct EditorLinkWorkspace: Sendable {
    public let id: String
    public let name: String
    public let root: URL

    public init(id: String, name: String, root: URL) {
        self.id = id
        self.name = name
        self.root = root
    }
}

extension LocalWorkspaceStore {
    public var editorLinkWorkspaces: [EditorLinkWorkspace] {
        workspaces.map { EditorLinkWorkspace(id: $0.id, name: $0.name, root: url(for: $0)) }
    }
}

/// What an opened URL means to the editor.
public enum EditorLinkOpening: Equatable, Sendable {
    case notEditorLink
    case outsideWorkspaces
    case open(URL)
}

/// `scheme://editor?workspace=..&path=..` and `scheme://editor?path=..` links.
public enum EditorLink {
    /// A file is opened only when it lies inside one of the workspaces.
    public static func opening(_ url: URL, scheme: String, workspaces: [EditorLinkWorkspace]) -> EditorLinkOpening {
        guard let file = fileURL(from: url, scheme: scheme, workspaces: workspaces) else { return .notEditorLink }
        return isInsideWorkspace(file, workspaces: workspaces) ? .open(file) : .outsideWorkspaces
    }

    /// The file a link names, or nil when it is not an editor link or names no usable path.
    /// A workspace path must be relative and free of "..".
    public static func fileURL(from url: URL, scheme: String, workspaces: [EditorLinkWorkspace]) -> URL? {
        guard let components = URLComponents(url: url, resolvingAgainstBaseURL: false),
              components.scheme?.lowercased() == scheme.lowercased()
        else { return nil }
        let parts = components.path.split(separator: "/").map(String.init)
        let isEditor = components.host?.lowercased() == "editor"
            || (components.host == nil && parts.first?.lowercased() == "editor")
        guard isEditor else { return nil }
        let workspaceRef = components.queryItems?.first(where: { $0.name.lowercased() == "workspace" })?.value
        if let workspaceRef {
            guard let workspace = workspaces.first(where: { $0.id == workspaceRef })
                    ?? workspaces.first(where: { $0.name.caseInsensitiveCompare(workspaceRef) == .orderedSame })
            else { return nil }
            guard let rawPath = components.queryItems?.first(where: { $0.name.lowercased() == "path" })?.value,
                  !rawPath.isEmpty,
                  !rawPath.hasPrefix("/"),
                  !rawPath.split(separator: "/").contains("..")
            else { return nil }
            return workspace.root.appendingPathComponent(rawPath).standardizedFileURL
        }
        let rawPath = components.queryItems?.first(where: { $0.name.lowercased() == "path" })?.value
            ?? (parts.count == 2 ? "/" + parts[1] : nil)
        guard let rawPath, !rawPath.isEmpty else { return nil }
        let fileURL = URL(fileURLWithPath: rawPath).standardizedFileURL
        guard fileURL.isFileURL, fileURL.path.hasPrefix("/") else { return nil }
        return fileURL
    }

    /// True when the file, with symlinks resolved, is a workspace root or lies under one.
    public static func isInsideWorkspace(_ fileURL: URL, workspaces: [EditorLinkWorkspace]) -> Bool {
        let candidate = fileURL.resolvingSymlinksInPath().standardizedFileURL.path
        return workspaces.contains { workspace in
            let root = workspace.root.resolvingSymlinksInPath().standardizedFileURL.path
            return candidate == root || candidate.hasPrefix(root + "/")
        }
    }
}
