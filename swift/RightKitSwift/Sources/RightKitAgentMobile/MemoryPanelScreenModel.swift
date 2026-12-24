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

    /// Keeps the draft and the form open when the store refuses it.
    public func save() async {
        isSaving = true
        if await store.add(draft) {
            draft = ""
            isAdding = false
        }
        isSaving = false
    }

    public func cancelAdding() {
        isAdding = false
        draft = ""
    }
}
