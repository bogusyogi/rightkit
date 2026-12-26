#if !os(watchOS)
// State of a memory screen: which project's store is shown and the fact being added.
import Foundation
import Observation
import RightKitFS

@MainActor
@Observable
public final class MemoryPanelScreenModel {
    public private(set) var store: MemoryPanelStore
    public private(set) var selectedProject: LocalWorkspace?
    public var draft = ""
    public var isAdding = false
    public private(set) var isSaving = false
    /// False when the host passed one fixed store; no project can then be chosen.
    public let usesProjectStore: Bool

    public init(store: MemoryPanelStore?, labels: MemoryPanelLabels) {
        usesProjectStore = store == nil
        self.store = store ?? .unavailable(labels: labels)
    }

    public var canSave: Bool { !isSaving && MemoryPanelStore.canSave(draft) }

    /// A project screen opens its first project; a fixed store is only loaded.
    public func appear(
        projects: [LocalWorkspace], open: (LocalWorkspace) -> MemoryPanelStore
    ) async {
        if usesProjectStore, let first = projects.first {
            await select(first, open: open)
        } else if !usesProjectStore {
            await store.load()
        }
    }

    public func select(_ project: LocalWorkspace, open: (LocalWorkspace) -> MemoryPanelStore) async {
        selectedProject = project
        store = open(project)
        await store.load()
    }

    /// Keeps the draft and the form open when the store refuses it. Nil when there is nothing to save or a
    /// save is already running; the flag is set before this returns, so a second tap starts nothing.
    @discardableResult
    public func save() -> Task<Void, Never>? {
        guard canSave else { return nil }
        isSaving = true
        let fact = draft
        let target = store
        return Task {
            if await target.add(fact) {
                draft = ""
                isAdding = false
            }
            isSaving = false
        }
    }

    public func cancelAdding() {
        isAdding = false
        draft = ""
    }
}
#endif
