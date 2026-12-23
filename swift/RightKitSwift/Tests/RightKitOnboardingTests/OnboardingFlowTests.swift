#if !os(watchOS) // RightKitSpeech is iOS/macOS
import RightKitSpeech
import Testing
@testable import RightKitOnboarding

private let pages = OnboardingPages(count: 5, modelChoice: 0, download: 1, microphone: 2, tryOut: 3)

@Test func savedStepIsRestoredAndSkipsAFinishedDownload() {
    let flow = OnboardingFlow(pages: pages)
    #expect(flow.initialStep == 0)
    #expect(flow.stepOnAppear(current: 0, saved: 9, modelReady: false) == 4)
    #expect(flow.stepOnAppear(current: 0, saved: 1, modelReady: true) == 2)
    #expect(flow.stepOnAppear(current: 0, saved: 1, modelReady: false) == 1)
    #expect(flow.stepToSave(-1) == 0)
}

@Test func aForcedStepIsLeftAlone() {
    let flow = OnboardingFlow(pages: pages, forcedStep: 1)
    #expect(flow.initialStep == 1)
    #expect(flow.stepOnAppear(current: 1, saved: 4, modelReady: true) == 1)
    #expect(flow.stepWhenModelReady(current: 1, modelReady: true) == 1)
    #expect(flow.stepToSave(1) == nil)
}

@Test func pageActions() {
    let flow = OnboardingFlow(pages: pages)
    #expect(flow.microphoneTestAction(step: 2, permissionGranted: true, isTesting: false) == .start)
    #expect(flow.microphoneTestAction(step: 2, permissionGranted: false, isTesting: false) == .unchanged)
    #expect(flow.microphoneTestAction(step: 3, permissionGranted: true, isTesting: true) == .stop)
    #expect(flow.preparesTryOut(step: 3))
    #expect(flow.continueFromModelChoice(.advance) == .go(2))
    #expect(flow.continueFromModelChoice(.finish) == .goAndFinishPreparing(1))
    #expect(flow.continueFromModelChoice(.download) == .askToDownload)
    #expect((0..<5).map(flow.primaryAction) == [.continueFromModelChoice, .download, .next, .next, .finishSetup])
    #expect(flow.previous(of: 0) == 0)
}
#endif
