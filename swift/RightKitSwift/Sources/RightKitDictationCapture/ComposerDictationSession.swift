#if os(iOS)
import AVFoundation
import Foundation
import Observation
import RightKitAudio
import RightKitSpeech

/// The sentences a composer dictation can fail with. The host supplies all of them.
public struct ComposerDictationMessages: Sendable {
    public var microphoneDenied: String
    public var modelMissing: String
    public var modelBusy: String
    public var noSpeech: String
    public var failed: String

    public init(microphoneDenied: String, modelMissing: String, modelBusy: String, noSpeech: String, failed: String) {
        self.microphoneDenied = microphoneDenied
        self.modelMissing = modelMissing
        self.modelBusy = modelBusy
        self.noSpeech = noSpeech
        self.failed = failed
    }
}

/// Tap-to-dictate into a text composer: microphone permission, model readiness, a record-only
/// session, one warm capture, and one on-device Parakeet decode when the capture stops.
@MainActor
@Observable
public final class ComposerDictationSession {
    private static let minimumSamples = 8_000

    public private(set) var isListening = false
    public private(set) var isStarting = false
    public private(set) var isTranscribing = false
    public private(set) var transcript = ""
    public private(set) var error: String?
    public private(set) var base = ""
    public private(set) var needsMicrophoneSettings = false
    public private(set) var needsModelDownload = false

    public var modelProgress: Double? { modelState().progress }
    public var modelDetail: String { modelState().detail }

    @ObservationIgnored private let messages: ComposerDictationMessages
    @ObservationIgnored private let modelState: @MainActor () -> ModelState
    @ObservationIgnored private let prepareModel: @MainActor () -> Void
    @ObservationIgnored private let selector: @MainActor (URL) -> SpeechEngineSelector
    @ObservationIgnored private var generation = 0
    @ObservationIgnored private var capture: WarmAudioCapture?
    @ObservationIgnored private var modelDirectory: URL?
    @ObservationIgnored private var interruptionToken: NSObjectProtocol?

    private struct ModelState {
        let readyDirectory: URL?
        let phase: ModelPhase
        let progress: Double?
        let detail: String
    }

    /// `setup` is read only when the model is needed, so creating a composer does not create the
    /// host's model store.
    public init<Model: ModelSetupModel>(
        messages: ComposerDictationMessages,
        setup: @escaping @MainActor () -> ModelSetupController<Model>,
        selector: @escaping @MainActor (URL) -> SpeechEngineSelector
    ) {
        self.messages = messages
        self.selector = selector
        modelState = {
            let controller = setup()
            return ModelState(
                readyDirectory: controller.readyModelDirectory,
                phase: controller.phase,
                progress: controller.activeDownloadProgress,
                detail: controller.detail
            )
        }
        prepareModel = { setup().startPreparingModel() }
    }

    public func toggle(capturing base: String) {
        if isListening || isStarting {
            if isListening, capture == nil { return }
            stop()
        } else if !isTranscribing {
            start(base: base)
        }
    }

    public func dismissError() {
        error = nil
        needsMicrophoneSettings = false
        needsModelDownload = false
    }

    public func downloadModel() {
        prepareModel()
        dismissError()
    }

    public func stop() {
        guard isStarting || isListening || isTranscribing else { return }
        generation += 1
        let current = generation
        removeInterruptionObserver()
        isStarting = false
        guard let capture else {
            isListening = false
            isTranscribing = false
            return
        }
        self.capture = nil
        let directory = modelDirectory
        let samples = capture.stopAndReturnSamples()
        Task { await self.finish(samples: samples, directory: directory, generation: current) }
    }

    private func start(base: String) {
        self.base = base.trimmingCharacters(in: .whitespacesAndNewlines)
        transcript = ""
        error = nil
        needsMicrophoneSettings = false
        needsModelDownload = false
        isListening = false
        isTranscribing = false
        isStarting = true
        generation += 1
        let current = generation
        Task { await self.begin(generation: current) }
    }

    private func begin(generation current: Int) async {
        guard await MicrophonePermission.request() else {
            guard current == generation else { return }
            isStarting = false
            error = messages.microphoneDenied
            needsMicrophoneSettings = true
            return
        }
        guard current == generation else { return }

        let model = modelState()
        guard let directory = model.readyDirectory else {
            isStarting = false
            let phase = model.phase
            if phase == .downloading || phase == .validating {
                error = messages.modelBusy
            } else {
                error = messages.modelMissing
                needsModelDownload = phase == .missing || phase == .failed
            }
            return
        }

        do {
            try await AudioSessionController.activate(.recordOnly)
        } catch {
            if current == generation {
                isStarting = false
                self.error = messages.failed
            }
            return
        }
        guard current == generation else {
            await releaseSession(generation: current)
            return
        }

        let capture = WarmAudioCapture(configuration: .init(retainSamples: true))
        do {
            try capture.start()
        } catch {
            isStarting = false
            self.error = messages.failed
            await releaseSession(generation: current)
            return
        }
        self.capture = capture
        modelDirectory = directory
        isStarting = false
        isListening = true
        installInterruptionObserver()
    }

    private func finish(samples: [Float], directory: URL?, generation current: Int) async {
        await releaseSession(generation: current)
        guard current == generation else { return }
        isListening = false

        guard samples.count >= Self.minimumSamples, let directory else {
            error = messages.noSpeech
            return
        }
        isTranscribing = true
        let selector = selector(directory)
        let result: Result<String, Error> = await Task.detached(priority: .userInitiated) {
            do {
                let engine = try selector.resolveWithFallback(.parakeet)
                return .success(try await engine.transcribe(samples: samples))
            } catch {
                return .failure(error)
            }
        }.value

        guard current == generation else { return }
        isTranscribing = false
        switch result {
        case .success(let text):
            let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
            if trimmed.isEmpty {
                error = messages.noSpeech
            } else {
                transcript = trimmed
            }
        case .failure:
            error = messages.failed
        }
    }

    private func releaseSession(generation current: Int) async {
        guard current == generation || (!isStarting && capture == nil) else { return }
        await AudioSessionController.deactivate()
    }

    private func installInterruptionObserver() {
        removeInterruptionObserver()
        interruptionToken = NotificationCenter.default.addObserver(
            forName: AVAudioSession.interruptionNotification,
            object: nil,
            queue: .main
        ) { [weak self] notification in
            let raw = notification.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt
            guard raw == AVAudioSession.InterruptionType.began.rawValue else { return }
            Task { @MainActor [weak self] in self?.stop() }
        }
    }

    private func removeInterruptionObserver() {
        if let interruptionToken {
            NotificationCenter.default.removeObserver(interruptionToken)
        }
        interruptionToken = nil
    }
}

extension ComposerDictationSession {
    public var hasNotice: Bool { error != nil || modelProgress != nil }

    public func canToggle(whileSubmitting isSubmitting: Bool) -> Bool { !isSubmitting && !isTranscribing }
}
#endif
