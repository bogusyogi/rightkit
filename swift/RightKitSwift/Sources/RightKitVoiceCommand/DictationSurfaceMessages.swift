import Foundation

/// The host's values for how a finished system surface looks.
public struct DictationSurfacePhases<Phase: Sendable>: Sendable {
    public var noSpeech: Phase
    public var copied: Phase
    public var ready: Phase
    public var failed: Phase
    public var cancelled: Phase

    public init(noSpeech: Phase, copied: Phase, ready: Phase, failed: Phase, cancelled: Phase) {
        self.noSpeech = noSpeech
        self.copied = copied
        self.ready = ready
        self.failed = failed
        self.cancelled = cancelled
    }
}

/// What the system surface shows as it is taken down.
public struct DictationSurfaceMessage<Phase: Sendable>: Sendable {
    public let status: String
    public let phase: Phase
    public let dismissalDelay: TimeInterval
    public let preview: String?
}

/// The host's wording for every way a recording ends.
public struct DictationSurfaceLabels: Sendable {
    public var startFailed: @Sendable (_ reason: String) -> String
    public var noTranscriptToCopy: String
    public var copied: String
    public var ready: String
    public var noWords: String
    public var noAudio: String
    public var silenceDiscarded: String
    public var cancelled: String
    public var discarded: String
    public var commandReady: String
    public var transcriptionFailed: String

    public init(
        startFailed: @escaping @Sendable (_ reason: String) -> String,
        noTranscriptToCopy: String, copied: String, ready: String, noWords: String, noAudio: String,
        silenceDiscarded: String, cancelled: String, discarded: String, commandReady: String,
        transcriptionFailed: String
    ) {
        self.startFailed = startFailed
        self.noTranscriptToCopy = noTranscriptToCopy
        self.copied = copied
        self.ready = ready
        self.noWords = noWords
        self.noAudio = noAudio
        self.silenceDiscarded = silenceDiscarded
        self.cancelled = cancelled
        self.discarded = discarded
        self.commandReady = commandReady
        self.transcriptionFailed = transcriptionFailed
    }

    public func message<Phase>(
        for ending: DictationCaptureEnding, phases: DictationSurfacePhases<Phase>
    ) -> DictationSurfaceMessage<Phase> {
        switch ending {
        case let .startFailed(reason):
            return make(startFailed(reason), phases.failed)
        case let .spokenCommandCopy(preview, didCopy):
            return make(
                preview.isEmpty ? noTranscriptToCopy : (didCopy ? copied : ready),
                preview.isEmpty ? phases.noSpeech : (didCopy ? phases.copied : phases.ready),
                preview: preview
            )
        case .noWords:
            return make(noWords, phases.noSpeech)
        case .noAudio:
            return make(noAudio, phases.failed)
        case let .cancelled(initialSilence):
            return make(
                initialSilence ? silenceDiscarded : cancelled, phases.cancelled,
                delay: initialSilence ? 2.0 : 1.5
            )
        case .interrupted: return make(transcriptionFailed, phases.failed)
        }
    }

    public func message<Phase>(
        for ending: DictationSurfaceEnding, phases: DictationSurfacePhases<Phase>
    ) -> DictationSurfaceMessage<Phase> {
        switch ending {
        case .noWords: return make(noWords, phases.noSpeech)
        case .discarded: return make(discarded, phases.cancelled, delay: 1.5)
        case .commandReady: return make(commandReady, phases.ready, delay: 0)
        case let .noTranscriptToCopy(preview): return make(noTranscriptToCopy, phases.noSpeech, preview: preview)
        case let .copied(preview): return make(copied, phases.copied, preview: preview)
        case let .ready(preview): return make(ready, phases.ready, preview: preview)
        case .failed: return make(transcriptionFailed, phases.failed)
        }
    }

    private func make<Phase>(
        _ status: String, _ phase: Phase, delay: TimeInterval = 4.0, preview: String? = nil
    ) -> DictationSurfaceMessage<Phase> {
        DictationSurfaceMessage(status: status, phase: phase, dismissalDelay: delay, preview: preview)
    }
}
