#if !os(watchOS)
import Foundation
import Observation
import RightKitAgentClient

public struct SkillCatalogEntry: Identifiable, Codable, Equatable, Sendable {
    public enum Category: String, Codable, Sendable {
        case tool
        case behavioral
    }

    public enum Lifecycle: String, Codable, Sendable {
        case proposed
        case quarantined
        case benchmarked
        case approved
        case active
        case retired
    }

    public enum SourceScope: String, Codable, Sendable {
        case bundled
        case user
        case workspaceCompatibility = "workspace_compatibility"
        case workspace
    }

    public var id: String { name }
    public var name: String
    public var description: String
    public var category: Category
    public var lifecycle: Lifecycle
    public var isActive: Bool
    public var scope: SourceScope
    public var tags: [String]
    public var version: String?
    public var author: String?
    public var sourcePath: String

    public init(
        name: String,
        description: String,
        category: Category,
        lifecycle: Lifecycle,
        isActive: Bool,
        scope: SourceScope,
        tags: [String],
        version: String?,
        author: String?,
        sourcePath: String
    ) {
        self.name = name
        self.description = description
        self.category = category
        self.lifecycle = lifecycle
        self.isActive = isActive
        self.scope = scope
        self.tags = tags
        self.version = version
        self.author = author
        self.sourcePath = sourcePath
    }
}

public protocol SkillCatalogSource: Sendable {
    func fetchCatalog() async throws -> [SkillCatalogEntry]
}

public struct LocalSkillCatalogSource: SkillCatalogSource {
    public let roots: [String]
    public let bundledRoot: String?
    private let runtime: LocalRuntimeBridge
    public init(
        runtime: LocalRuntimeBridge,
        roots: [String] = [],
        bundledRoot: String? = nil
    ) {
        self.runtime = runtime
        self.roots = roots
        self.bundledRoot = bundledRoot
    }
    public func fetchCatalog() async throws -> [SkillCatalogEntry] {
        var catalogRoots = roots.map { LocalRuntimeBridge.SkillsCatalogRoot(scope: "workspace", path: $0) }
        if let bundledRoot {
            catalogRoots.append(.init(scope: "bundled", path: bundledRoot))
        }
        let entries = try await runtime.listSkillsCatalog(roots: catalogRoots)
        return try JSONDecoder().decode([SkillCatalogEntry].self,
            from: JSONSerialization.data(withJSONObject: entries))
    }
}

@MainActor
@Observable
public final class SkillsCatalogStore {
    public private(set) var entries: [SkillCatalogEntry] = []
    public private(set) var isLoading = false
    public private(set) var loadError: String?
    public var searchQuery: String = ""

    public private(set) var installingName: String?
    public private(set) var installedNames: Set<String> = []
    public var installError: String?

    private let source: SkillCatalogSource

    public init(source: SkillCatalogSource) {
        self.source = source
    }

    public func load() async {
        isLoading = true
        loadError = nil
        defer { isLoading = false }
        do {
            entries = try await source.fetchCatalog()
        } catch {
            loadError = (error as? LocalizedError)?.errorDescription ?? error.localizedDescription
        }
    }

    /// One install runs at a time; a second request while one runs is ignored.
    public func install(_ entry: SkillCatalogEntry, using install: @escaping @MainActor (SkillCatalogEntry) async throws -> Void) {
        guard installingName == nil else { return }
        installingName = entry.name
        Task {
            defer { installingName = nil }
            do {
                try await install(entry)
                installedNames.insert(entry.name)
            } catch {
                installError = (error as? LocalizedError)?.errorDescription ?? error.localizedDescription
            }
        }
    }

    public var filteredEntries: [SkillCatalogEntry] {
        let needle = searchQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !needle.isEmpty else { return entries }
        return entries.filter { entry in
            entry.name.lowercased().contains(needle)
                || entry.description.lowercased().contains(needle)
                || entry.tags.contains { $0.lowercased().contains(needle) }
        }
    }
}

/// Sends a catalog skill to a paired computer, without its front matter.
public enum SkillInstallSource {
    static func slug(for name: String) -> String {
        String(name.map { $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-" || $0 == "_") ? $0 : "-" })
    }

    static func body(of text: String) -> String {
        for marker in ["---", "+++"] where text.hasPrefix(marker) {
            let rest = text.dropFirst(marker.count)
            if let close = rest.range(of: "\n\(marker)") {
                return String(rest[close.upperBound...]).trimmingCharacters(in: .whitespacesAndNewlines)
            }
        }
        return text.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    public static func install(_ entry: SkillCatalogEntry, on client: any DaemonClienting) async throws {
        let text = try String(contentsOfFile: entry.sourcePath, encoding: .utf8)
        try await client.installSkill(
            slug: slug(for: entry.name), content: body(of: text), name: entry.name,
            description: entry.description, tags: entry.tags
        )
    }
}

/// An install action for catalog skills and the name of the target it installs on.
public struct SkillInstallOffer {
    public let targetLabel: String
    public let install: @MainActor (SkillCatalogEntry) async throws -> Void
}

extension SkillInstallSource {
    /// Only a cloud target with a live client takes skills; a computer refuses an install from a phone.
    public static func offer(on target: DaemonConfig?, client: (any DaemonClienting)?) -> SkillInstallOffer? {
        guard let target, target.targetKind == .cloud, let client else { return nil }
        return SkillInstallOffer(targetLabel: target.label) { entry in try await install(entry, on: client) }
    }
}

extension SkillsCatalogStore {
    public func isInstalling(_ entry: SkillCatalogEntry) -> Bool { installingName == entry.name }

    public func isInstalled(_ entry: SkillCatalogEntry) -> Bool { installedNames.contains(entry.name) }

    public func canInstall(_ entry: SkillCatalogEntry) -> Bool { !isInstalling(entry) && !isInstalled(entry) }
}
#endif
