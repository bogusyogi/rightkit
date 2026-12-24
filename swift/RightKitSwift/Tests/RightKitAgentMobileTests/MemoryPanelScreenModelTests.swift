import RightKitFS
import Testing
@testable import RightKitAgentMobile

@MainActor private let labels = MemoryPanelLabels(
    projectScope: "Project", unavailable: "unavailable", loadFailed: { $0 }, deleteFailed: { $0 },
    pinFailed: { $0 })

@MainActor
private final class Facts {
    var saved: [String] = []
    var refuses = false

    func store() -> MemoryPanelStore {
        MemoryPanelStore(labels: labels, loader: { [] }, writer: { fact in
            if self.refuses { throw MemoryStorageFailure("refused") }
            self.saved.append(fact)
        })
    }
}

@MainActor
@Test func aProjectScreenOpensItsFirstProjectAndAFixedStoreOnlyLoads() async {
    let projects = [LocalWorkspace(name: "a", relativePath: "a"), LocalWorkspace(name: "b", relativePath: "b")]
    let facts = Facts()
    var opened: [String] = []
    let screen = MemoryPanelScreenModel(store: nil, labels: labels)
    await screen.appear(projects: projects) {
        opened.append($0.name)
        return facts.store()
    }
    #expect(opened == ["a"])
    #expect(screen.selectedProject?.name == "a")
    let fixed = MemoryPanelScreenModel(store: facts.store(), labels: labels)
    await fixed.appear(projects: projects) {
        Issue.record("a fixed store opened a project")
        opened.append($0.name)
        return facts.store()
    }
    #expect(fixed.selectedProject == nil)
}

@MainActor
@Test func aSecondSaveWhileOneRunsStoresNothingMore() async {
    let facts = Facts()
    let screen = MemoryPanelScreenModel(store: facts.store(), labels: labels)
    screen.isAdding = true
    screen.draft = "fact"
    let first = screen.save()
    #expect(screen.isSaving)
    #expect(screen.save() == nil)
    await first?.value
    #expect(facts.saved == ["fact"])
    #expect(screen.draft.isEmpty)
    #expect(!screen.isAdding)
    #expect(!screen.isSaving)
}

@MainActor
@Test func aRefusedFactKeepsTheDraftAndCancelDropsIt() async {
    let facts = Facts()
    facts.refuses = true
    let screen = MemoryPanelScreenModel(store: facts.store(), labels: labels)
    screen.isAdding = true
    screen.draft = "fact"
    await screen.save()?.value
    #expect(screen.draft == "fact")
    #expect(screen.isAdding)
    screen.cancelAdding()
    #expect(screen.draft.isEmpty)
    #expect(!screen.isAdding)
}
