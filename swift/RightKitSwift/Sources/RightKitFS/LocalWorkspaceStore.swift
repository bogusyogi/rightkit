// On-device workspace list: create, import, delete and size, persisted in UserDefaults.
import Foundation
import Observation

public struct LocalWorkspace: Codable, Identifiable, Equatable, Sendable {
    public var id: String
    public var name: String
    public var relativePath: String
    public var createdAt: Date
    public var source: String?

    public init(
        id: String = UUID().uuidString,
        name: String,
        relativePath: String,
        createdAt: Date = Date(),
        source: String? = nil
    ) {
        self.id = id
        self.name = name
        self.relativePath = relativePath
        self.createdAt = createdAt
        self.source = source
    }
}

@MainActor
@Observable
public final class LocalWorkspaceStore {
    private let defaultsKey: String


    public private(set) var workspaces: [LocalWorkspace] = []
    public var lastError: String?
    public let root: URL
    public let isRootAvailable: Bool

    private let defaults: UserDefaults

    /// `resolveRoot` names the workspaces directory; when it throws, `unavailableRoot` stands in and
    /// `lastError` says why.
    public init(
        defaultsKey: String,
        unavailableRoot: URL,
        resolveRoot: () throws -> URL,
        defaults: UserDefaults = .standard
    ) {
        self.defaultsKey = defaultsKey
        self.defaults = defaults
        let resolved: URL?
        let failure: String?
        do {
            resolved = try resolveRoot()
            failure = nil
        } catch {
            resolved = nil
            failure = "Shared workspace storage is unavailable: \(error)"
        }
        root = resolved ?? unavailableRoot
        isRootAvailable = resolved != nil
        lastError = failure
        load()
    }

    public func url(for workspace: LocalWorkspace) -> URL {
        root.appendingPathComponent(workspace.relativePath, isDirectory: true)
    }

    private func load() {
        guard let data = defaults.data(forKey: defaultsKey),
              let decoded = try? JSONDecoder().decode([LocalWorkspace].self, from: data)
        else { return }
        workspaces = decoded
    }

    private func persist() {
        guard let data = try? JSONEncoder().encode(workspaces) else { return }
        defaults.set(data, forKey: defaultsKey)
    }

    @discardableResult
    public func create(named name: String) -> LocalWorkspace? {
        let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            lastError = "Give the workspace a name."
            return nil
        }

        let slug = trimmed
            .replacingOccurrences(of: "[^A-Za-z0-9._-]", with: "-", options: .regularExpression)
            .trimmingCharacters(in: CharacterSet(charactersIn: "-."))
        let folder = slug.isEmpty ? UUID().uuidString : "\(slug)-\(UUID().uuidString.prefix(8))"

        let target = root.appendingPathComponent(folder, isDirectory: true)
        do {
            try FileManager.default.createDirectory(at: target, withIntermediateDirectories: true)
            try excludeFromBackup(target)
        } catch {
            lastError = "Could not create the workspace: \(error.localizedDescription)"
            return nil
        }

        let workspace = LocalWorkspace(name: trimmed, relativePath: folder)
        workspaces.append(workspace)
        persist()
        return workspace
    }

    /// Copies a folder in as a new workspace, holding the access a file picker granted to it while it copies.
    @discardableResult
    public func importFolder(_ sourceURL: URL) -> LocalWorkspace? {
        let scoped = sourceURL.startAccessingSecurityScopedResource()
        defer { if scoped { sourceURL.stopAccessingSecurityScopedResource() } }
        let name = sourceURL.lastPathComponent.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !name.isEmpty else {
            lastError = "Selected folder has no usable name."
            return nil
        }
        let folder = "import-\(UUID().uuidString)"
        let target = root.appendingPathComponent(folder, isDirectory: true)
        do {
            try FileManager.default.createDirectory(
                at: root,
                withIntermediateDirectories: true
            )
            try FileManager.default.copyItem(at: sourceURL, to: target)
            try excludeFromBackup(target)
        } catch {
            try? FileManager.default.removeItem(at: target)
            lastError = "Could not import folder: \(error.localizedDescription)"
            return nil
        }
        let workspace = LocalWorkspace(
            name: name,
            relativePath: folder,
            source: sourceURL.lastPathComponent
        )
        workspaces.append(workspace)
        persist()
        lastError = nil
        return workspace
    }

    public func delete(_ workspace: LocalWorkspace) {
        try? FileManager.default.removeItem(at: url(for: workspace))
        workspaces.removeAll { $0.id == workspace.id }
        persist()
    }

    public func setSource(_ source: String, for workspace: LocalWorkspace) {
        guard let index = workspaces.firstIndex(where: { $0.id == workspace.id }) else { return }
        workspaces[index].source = source
        persist()
    }

    public func sizeOnDisk(_ workspace: LocalWorkspace) -> Int64? {
        let root = url(for: workspace)
        guard let walker = FileManager.default.enumerator(
            at: root,
            includingPropertiesForKeys: [.totalFileAllocatedSizeKey, .isRegularFileKey]
        ) else { return nil }

        var total: Int64 = 0
        for case let fileURL as URL in walker {
            let values = try? fileURL.resourceValues(forKeys: [.totalFileAllocatedSizeKey, .isRegularFileKey])
            guard values?.isRegularFile == true, let size = values?.totalFileAllocatedSize else { continue }
            total += Int64(size)
        }
        return total
    }

    private func excludeFromBackup(_ url: URL) throws {
        var url = url
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try url.setResourceValues(values)
    }
}
