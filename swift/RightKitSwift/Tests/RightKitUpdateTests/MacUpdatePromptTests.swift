#if os(macOS)
import Testing
@testable import RightKitUpdate

@Test func anUpdateCardOffersItsChoicesByPhase() {
    #expect(MacUpdatePrompt.Phase.available.choices == [.install, .later])
    #expect(MacUpdatePrompt.Phase.restart.choices == [.restart])
    #expect(MacUpdatePrompt.Phase.installing.choices.isEmpty)
}

@Test func anUpdateCardCannotBeClosedWhileItInstalls() {
    for phase in [MacUpdatePrompt.Phase.downloading(nil), .extracting(0.5), .installing] {
        #expect(phase.isInstalling)
        #expect(phase.closeChoice == nil)
    }
    for phase in [MacUpdatePrompt.Phase.available, .restart] {
        #expect(!phase.isInstalling)
        #expect(phase.closeChoice == .close)
    }
}
#endif
