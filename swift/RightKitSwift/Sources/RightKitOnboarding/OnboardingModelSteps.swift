#if !os(watchOS) // RightKitSpeech is iOS/macOS
import RightKitAudio
import RightKitSpeech

/// Runs ``OnboardingFlow`` against the model controller: what happens when the flow appears, changes
/// page, continues past the model page and starts the download. The host owns the page, the saved
/// page, the consent sheet, the try-out baseline and the microphone.
@MainActor
public struct OnboardingModelSteps<Model: ModelSetupModel> {
    private let flow: OnboardingFlow
    private let models: ModelSetupController<Model>
    private let step: @MainActor () -> Int
    private let setStep: @MainActor (Int) -> Void
    private let setAsksDownloadConsent: @MainActor (Bool) -> Void
    private let resetTryOut: @MainActor () -> Void

    public init(
        flow: OnboardingFlow,
        models: ModelSetupController<Model>,
        step: @escaping @MainActor () -> Int,
        setStep: @escaping @MainActor (Int) -> Void,
        setAsksDownloadConsent: @escaping @MainActor (Bool) -> Void,
        resetTryOut: @escaping @MainActor () -> Void
    ) {
        self.flow = flow
        self.models = models
        self.step = step
        self.setStep = setStep
        self.setAsksDownloadConsent = setAsksDownloadConsent
        self.resetTryOut = resetTryOut
    }

    /// Selects `required` unless the controller is busy, then restores the saved page.
    public func appear(requiring required: Model, saved: Int) {
        if models.selectedModel != required, !models.phase.isBusy {
            models.selectModel(required)
        }
        let restored = flow.stepOnAppear(current: step(), saved: saved, modelReady: models.phase == .ready)
        setStep(restored)
        prepareTryOut(on: restored)
    }

    public func stepChanged(
        to newStep: Int,
        save: (Int) -> Void,
        microphoneGranted: Bool,
        isTestingMicrophone: Bool,
        toggleMicrophoneTest: @escaping @MainActor () async -> Void
    ) {
        if let saved = flow.stepToSave(newStep) { save(saved) }
        switch flow.microphoneTestAction(
            step: newStep, permissionGranted: microphoneGranted, isTesting: isTestingMicrophone
        ) {
        case .start, .stop:
            Task { await toggleMicrophoneTest() }
        case .unchanged:
            break
        }
        prepareTryOut(on: newStep)
    }

    public func modelPhaseChanged(to phase: ModelPhase) {
        guard phase == .ready else { return }
        setStep(flow.stepWhenModelReady(current: step(), modelReady: models.phase == .ready))
        if flow.preparesTryOut(step: step()) { models.warmSelectedModelIfReady() }
    }

    public func continueFromModelChoice() {
        switch flow.continueFromModelChoice(models.phase.choiceContinuation) {
        case .go(let next):
            setStep(next)
        case .goAndFinishPreparing(let next):
            setStep(next)
            retryDownload()
        case .askToDownload:
            promptForNetworkIfMetered()
        }
    }

    /// Asks before downloading over a metered network, otherwise starts the download.
    public func promptForNetworkIfMetered() {
        Task {
            await ModelDownloadConsent.request(
                askConsent: { setAsksDownloadConsent(true) },
                proceed: { beginDownload(allowsCellular: $0) }
            )
        }
    }

    public func beginDownload(allowsCellular: Bool) {
        setAsksDownloadConsent(false)
        setStep(flow.pages.download)
        models.startDownload(allowsCellular: allowsCellular)
    }

    public func retryDownload() {
        models.startPreparingModelIfIdle()
    }

    public func goBack() {
        setStep(flow.previous(of: step()))
    }

    public func goForward() {
        setStep(step() + 1)
    }

    /// The download page's button once the model is ready.
    public func leaveDownload() {
        setStep(flow.pages.microphone)
    }

    /// The last page's button: the next run of setup starts from its first page.
    public func finishSetup(save: (Int) -> Void, complete: () -> Void) {
        save(0)
        complete()
    }

    /// The try-out page's record button. A new take takes a new baseline first; stopping keeps it.
    public func toggleTryOut(
        isRecording: Bool,
        isTranscribing: Bool,
        toggle: @escaping @MainActor () async -> Void
    ) {
        if !isRecording, !isTranscribing { resetTryOut() }
        Task { await toggle() }
    }

    private func prepareTryOut(on page: Int) {
        guard flow.preparesTryOut(step: page) else { return }
        resetTryOut()
        models.warmSelectedModelIfReady()
    }
}
#endif
