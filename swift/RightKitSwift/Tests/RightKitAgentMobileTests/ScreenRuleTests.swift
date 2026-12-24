#if os(iOS) || os(macOS)
import RightKitAgentClient
import Testing
@testable import RightKitAgentMobile

@Test func aPickedPromptJoinsTheDraftAndAPickedActionRunsOnce() {
    var composer = "a"
    var pending: String?
    AgentPaletteSelection.pick(.insertPrompt(body: "b"), composer: &composer, pendingAction: &pending)
    AgentPaletteSelection.pick(.action(id: "open"), composer: &composer, pendingAction: &pending)
    #expect(composer == "a\nb")
    let first = AgentPaletteSelection.take(&pending)
    let second = AgentPaletteSelection.take(&pending)
    #expect(first == "open")
    #expect(second == nil)
}

@Test func aRemovalNeedsConfirmingAndUndoesOnce() {
    var removal = ConfirmedRemoval<String>()
    removal.pending = "chat"
    let first = removal.confirm()
    let second = removal.confirm()
    #expect(first == "chat")
    #expect(second == nil)
    removal.didRemove("chat")
    var restored: [String] = []
    removal.undo { restored.append($0) }
    removal.undo { restored.append($0) }
    #expect(restored == ["chat"])
}
#endif
