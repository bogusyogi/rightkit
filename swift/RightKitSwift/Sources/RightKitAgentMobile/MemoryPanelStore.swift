import Foundation
import Observation

public struct MemoryItem: Identifiable, Equatable {
    public let id: String
    public var scope: String
    public var content: String
    public var createdAt: String
    public var accessCount: Int
    public var pinned: Bool

    /// `createdAt` as a date; nil when it is not the ISO 8601 text this store writes.
    public var createdDate: Date? { ISO8601DateFormatter().date(from: createdAt) }

    public init(id: String, scope: String, content: String, createdAt: String, accessCount: Int, pinned: Bool) {
        self.id = id
        self.scope = scope
        self.content = content
        self.createdAt = createdAt
        self.accessCount = accessCount
        self.pinned = pinned
    }
}

/// The host's wording for memory storage.
public struct MemoryPanelLabels {
    public let projectScope: String
    public let unavailable: String
    public let loadFailed: (String) -> String
    public let deleteFailed: (String) -> String
    public let pinFailed: (String) -> String

    public init(
        projectScope: String, unavailable: String, loadFailed: @escaping (String) -> String,
        deleteFailed: @escaping (String) -> String, pinFailed: @escaping (String) -> String
    ) {
        self.projectScope = projectScope
        self.unavailable = unavailable
        self.loadFailed = loadFailed
        self.deleteFailed = deleteFailed
        self.pinFailed = pinFailed
    }
}

@MainActor
@Observable
public final class MemoryPanelStore {
    public private(set) var items: [MemoryItem] = []
    public private(set) var isLoading = false
    public var errorMessage: String?

    private let loader: @MainActor () async throws -> [MemoryItem]
    private let deleter: @MainActor (String) async throws -> Void
    private let pinner: @MainActor (String, Bool) async throws -> Void
    private let writer: (@MainActor (String) async throws -> Void)?
    private let labels: MemoryPanelLabels
    public var canWrite: Bool { writer != nil }
    public static let contentLimit = 4_000
    public static func canSave(_ draft: String) -> Bool {
        !draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && draft.count <= contentLimit
    }
    public var pinnedItems: [MemoryItem] { items.filter(\.pinned) }
    public var unpinnedItems: [MemoryItem] { items.filter { !$0.pinned } }

    public init(
        labels: MemoryPanelLabels,
        loader: @escaping @MainActor () async throws -> [MemoryItem],
        deleter: (@MainActor (String) async throws -> Void)? = nil,
        pinner: (@MainActor (String, Bool) async throws -> Void)? = nil,
        writer: (@MainActor (String) async throws -> Void)? = nil
    ) {
        let unavailable = labels.unavailable
        self.labels = labels
        self.loader = loader
        self.deleter = deleter ?? { _ in throw MemoryStorageFailure(unavailable) }
        self.pinner = pinner ?? { _, _ in throw MemoryStorageFailure(unavailable) }
        self.writer = writer
    }

    /// A store whose every read and change reports that storage is unavailable.
    public static func unavailable(labels: MemoryPanelLabels) -> MemoryPanelStore {
        let message = labels.unavailable
        return MemoryPanelStore(labels: labels, loader: { throw MemoryStorageFailure(message) })
    }

    public static func local(
        storageDir storage: String, runtime: LocalRuntimeBridge, labels: MemoryPanelLabels
    ) -> MemoryPanelStore {
        return MemoryPanelStore(labels: labels, loader: {
            let rows = try await runtime.listMemories(storageDir: storage, scope: "project")
            return try rows.map { value in
                guard let row = value as? [String: Any], let id = row["id"] as? String,
                      let content = row["content"] as? String else { throw MemoryStorageFailure(labels.unavailable) }
                return MemoryItem(id: id, scope: labels.projectScope, content: content,
                    createdAt: row["created_at"] as? String ?? "", accessCount: row["access_count"] as? Int ?? 0,
                    pinned: row["pinned"] as? Bool ?? false)
            }
        }, deleter: { id in
            _ = try await runtime.deleteMemory(storageDir: storage, id: id)
        }, pinner: { id, pinned in
            try await runtime.pinMemory(storageDir: storage, id: id, pinned: pinned)
        }, writer: { content in
            try await runtime.writeMemory(storageDir: storage, id: UUID().uuidString,
                content: content, createdAt: ISO8601DateFormatter().string(from: Date()))
        })
    }

    public func add(_ content: String) async -> Bool {
        guard let writer else { return false }
        do {
            try await writer(content)
            await load()
            return errorMessage == nil
        } catch {
            errorMessage = error.localizedDescription
            return false
        }
    }

    public func load() async {
        isLoading = true
        errorMessage = nil
        defer { isLoading = false }
        do {
            items = try await loader()
        } catch {
            errorMessage = labels.loadFailed(error.localizedDescription)
        }
    }

    public func delete(_ item: MemoryItem) async {
        let previous = items
        items.removeAll { $0.id == item.id }
        do {
            try await deleter(item.id)
        } catch {
            items = previous
            errorMessage = labels.deleteFailed(error.localizedDescription)
        }
    }

    public func setPinned(_ item: MemoryItem, pinned: Bool) async {
        guard let index = items.firstIndex(where: { $0.id == item.id }) else { return }
        let previous = items[index].pinned
        items[index].pinned = pinned
        do {
            try await pinner(item.id, pinned)
        } catch {
            items[index].pinned = previous
            errorMessage = labels.pinFailed(error.localizedDescription)
        }
    }
}

public struct MemoryStorageFailure: LocalizedError {
    private let message: String
    public init(_ message: String) { self.message = message }
    public var errorDescription: String? { message }
}

extension MemoryPanelStore {
    public var showsFirstLoad: Bool { isLoading && items.isEmpty }
}

extension MemoryPanelStore {
    public static func canSave(_ draft: String, isSaving: Bool) -> Bool { !isSaving && canSave(draft) }
}
