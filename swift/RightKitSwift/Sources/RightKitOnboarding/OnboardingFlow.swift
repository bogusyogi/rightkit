#if !os(watchOS) // RightKitSpeech is iOS/macOS
import Foundation
import RightKitAudio
import RightKitSpeech
import RightKitStore

/// Which pages of a host's setup flow have behaviour. The host supplies the pages themselves.
public struct OnboardingPages: Equatable, Sendable {
    public var count: Int
    public var modelChoice: Int
    public var download: Int
    public var microphone: Int
    public var tryOut: Int

    public init(count: Int, modelChoice: Int, download: Int, microphone: Int, tryOut: Int) {
        self.count = count
        self.modelChoice = modelChoice
        self.download = download
        self.microphone = microphone
        self.tryOut = tryOut
    }

    public var range: SetupStepRange { SetupStepRange(count: count) }
}

/// The step rules of a setup flow that downloads a model, asks for the microphone and lets the user
/// try it. A `forcedStep` (a test launch) is shown as asked: nothing is restored, saved or skipped.
public struct OnboardingFlow: Equatable, Sendable {
    public let pages: OnboardingPages
    public let forcedStep: Int?

    public init(pages: OnboardingPages, forcedStep: Int? = nil) {
        self.pages = pages
        self.forcedStep = forcedStep.map(pages.range.clamp)
    }

    public var isForced: Bool { forcedStep != nil }
    public var initialStep: Int { forcedStep ?? 0 }

    /// The page to show when the flow appears, given the saved one.
    public func stepOnAppear(current: Int, saved: Int, modelReady: Bool) -> Int {
        guard !isForced else { return current }
        return stepWhenModelReady(current: pages.range.clamp(saved), modelReady: modelReady)
    }

    /// The download page moves on by itself once the model is ready.
    public func stepWhenModelReady(current: Int, modelReady: Bool) -> Int {
        guard !isForced, current == pages.download, modelReady else { return current }
        return pages.microphone
    }

    /// The page to save, or nil when nothing should be saved.
    public func stepToSave(_ step: Int) -> Int? {
        isForced ? nil : pages.range.clamp(step)
    }

    public func microphoneTestAction(step: Int, permissionGranted: Bool, isTesting: Bool) -> MicrophoneTestStepAction {
        .onPageChange(isMicrophonePage: step == pages.microphone, permissionGranted: permissionGranted, isTesting: isTesting)
    }

    /// The try-out page takes a new baseline and warms the model.
    public func preparesTryOut(step: Int) -> Bool { step == pages.tryOut }

    public enum ContinueEffect: Equatable, Sendable {
        case go(Int)
        /// Show the page, then finish preparing the files already on disk.
        case goAndFinishPreparing(Int)
        case askToDownload
    }

    public func continueFromModelChoice(_ continuation: ModelChoiceContinuation) -> ContinueEffect {
        switch continuation {
        case .advance: .go(pages.microphone)
        case .finish: .goAndFinishPreparing(pages.download)
        case .download: .askToDownload
        }
    }

    public enum PrimaryAction: Equatable, Sendable {
        case continueFromModelChoice
        case download
        case finishSetup
        case next
    }

    /// What the forward button does on a page. The download page follows the model's own state.
    public func primaryAction(step: Int) -> PrimaryAction {
        if step == pages.download { return .download }
        if step == pages.modelChoice { return .continueFromModelChoice }
        if step == pages.count - 1 { return .finishSetup }
        return .next
    }

    public func previous(of step: Int) -> Int { max(0, step - 1) }

    /// Whether the app opens on its home screen. A forced page keeps setup up until it is finished.
    public func showsHome(completed: Bool, forceHome: Bool, forcedFinished: Bool) -> Bool {
        (completed || forceHome) && (!isForced || forcedFinished)
    }

    /// Launch may run a queued shortcut once setup is done, or when a test launch completes it.
    public func mayRunShortcutAtLaunch(completed: Bool, completedByLaunch: Bool) -> Bool {
        completed || completedByLaunch
    }

    /// Sends the user back through the flow from its first page, for a release that removed their model.
    public static func restart(completedKey: String, stepKey: String, in defaults: UserDefaults = .standard) {
        defaults.set(false, forKey: completedKey)
        defaults.set(0, forKey: stepKey)
    }
}
#endif
