import Foundation

/// Which fact about a try-out recording the page shows when several hold at once. The host words them.
public struct OnboardingTryOutState: Equatable, Sendable {
    public enum Composer: Equatable, Sendable {
        case transcript, modelMissing, listening, transcribing, placeholder
    }

    public enum RecordButton: Equatable, Sendable {
        case waitingForModel, transcribing, stop, start
    }

    public enum Status: Equatable, Sendable {
        /// `host` is the recorder's own status line.
        case modelMissing, loadingModel, warming, transcribing, host
    }

    private let transcript: String
    private let isModelReady: Bool
    private let isRecording: Bool
    private let isTranscribing: Bool
    private let isModelWarming: Bool

    public init(
        transcript: String, isModelReady: Bool, isRecording: Bool, isTranscribing: Bool, isModelWarming: Bool
    ) {
        self.transcript = transcript
        self.isModelReady = isModelReady
        self.isRecording = isRecording
        self.isTranscribing = isTranscribing
        self.isModelWarming = isModelWarming
    }

    /// A transcript already there stays on screen whatever the recorder is doing.
    public var composer: Composer {
        if !transcript.isEmpty { return .transcript }
        if !isModelReady { return .modelMissing }
        if isRecording { return .listening }
        if isTranscribing { return .transcribing }
        return .placeholder
    }

    /// Whether the transcript has more than white space.
    public var hasDraft: Bool {
        !transcript.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    public var recordButton: RecordButton {
        if !isModelReady { return .waitingForModel }
        if isTranscribing { return .transcribing }
        return isRecording ? .stop : .start
    }

    public var isRecordDisabled: Bool { isTranscribing || !isModelReady }

    public var status: Status {
        if !isModelReady { return .modelMissing }
        if isTranscribing, isModelWarming { return .loadingModel }
        if isModelWarming { return .warming }
        if isTranscribing { return .transcribing }
        return .host
    }
}
