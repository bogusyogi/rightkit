#if !os(watchOS)
import Foundation
import Observation

public struct ArtifactSurfaceMessages: Sendable {
    public var unreadable: @Sendable (_ count: Int) -> String
    public var deleteFailed: @Sendable (_ reason: String) -> String

    public init(
        unreadable: @escaping @Sendable (_ count: Int) -> String,
        deleteFailed: @escaping @Sendable (_ reason: String) -> String
    ) {
        self.unreadable = unreadable
        self.deleteFailed = deleteFailed
    }
}

public enum ArtifactStorageLayout {
    public static func artifactsRoot(in workspace: URL, directory: String) -> URL {
        workspace.appendingPathComponent("\(directory)/artifacts", isDirectory: true)
    }

    public static func artifactDirectory(in workspace: URL, directory: String, id: String) -> URL {
        artifactsRoot(in: workspace, directory: directory).appendingPathComponent(id, isDirectory: true)
    }

    public static func metaURL(_ artifactDirectory: URL) -> URL {
        artifactDirectory.appendingPathComponent("meta.json", isDirectory: false)
    }

    public static func contentURL(_ artifactDirectory: URL) -> URL {
        artifactDirectory.appendingPathComponent("content", isDirectory: false)
    }

    /// An artifact's stored text, or nil when it cannot be read.
    public static func content(in workspace: URL, directory: String, id: String) -> String? {
        let folder = artifactDirectory(in: workspace, directory: directory, id: id)
        return try? String(contentsOf: contentURL(folder), encoding: .utf8)
    }
}

@MainActor
@Observable
public final class ArtifactSurfaceStore {
    public private(set) var artifacts: [ArtifactRecord] = []
    public var lastError: String?

    private let workspace: URL
    private let directory: String
    private let messages: ArtifactSurfaceMessages
    private let fileManager: FileManager

    public init(
        workspace: URL,
        directory: String,
        messages: ArtifactSurfaceMessages,
        fileManager: FileManager = .default
    ) {
        self.workspace = workspace
        self.directory = directory
        self.messages = messages
        self.fileManager = fileManager
    }

    public func reload() {
        let root = ArtifactStorageLayout.artifactsRoot(in: workspace, directory: self.directory)
        guard let entries = try? fileManager.contentsOfDirectory(
            at: root,
            includingPropertiesForKeys: nil,
            options: [.skipsHiddenFiles]
        ) else {
            artifacts = []
            return
        }

        var loaded: [ArtifactRecord] = []
        var unreadable = 0
        for entry in entries {
            let metaURL = ArtifactStorageLayout.metaURL(entry)
            guard let data = try? Data(contentsOf: metaURL),
                  let record = try? JSONDecoder().decode(ArtifactRecord.self, from: data)
            else {
                unreadable += 1
                continue
            }
            loaded.append(record)
        }
        artifacts = loaded.sorted { $0.updatedAt > $1.updatedAt }
        lastError = unreadable > 0 ? messages.unreadable(unreadable) : nil
    }

    public func loadContent(for record: ArtifactRecord) -> String? {
        ArtifactStorageLayout.content(in: workspace, directory: directory, id: record.id)
    }

    public func delete(_ record: ArtifactRecord) {
        let folder = ArtifactStorageLayout.artifactDirectory(in: workspace, directory: directory, id: record.id)
        let trashRoot = workspace.appendingPathComponent("\(directory)/artifacts_trash", isDirectory: true)
        do {
            try fileManager.createDirectory(at: trashRoot, withIntermediateDirectories: true)
            let target = trashRoot.appendingPathComponent("\(record.id)-\(Int(Date().timeIntervalSince1970 * 1_000_000_000))")
            try fileManager.moveItem(at: folder, to: target)
            artifacts.removeAll { $0.id == record.id }
            lastError = nil
        } catch {
            lastError = messages.deleteFailed(error.localizedDescription)
        }
    }
}
#endif
