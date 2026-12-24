import Testing
@testable import RightKitOnboarding

private func state(
    _ transcript: String = "", ready: Bool = true, recording: Bool = false, transcribing: Bool = false,
    warming: Bool = false
) -> OnboardingTryOutState {
    OnboardingTryOutState(
        transcript: transcript, isModelReady: ready, isRecording: recording, isTranscribing: transcribing,
        isModelWarming: warming)
}

@Test func theTranscriptWinsTheComposerAndAMissingModelWinsTheRest() {
    #expect(state("hi", ready: false, recording: true, transcribing: true).composer == .transcript)
    #expect(state(ready: false, recording: true, transcribing: true).composer == .modelMissing)
    #expect(state(recording: true, transcribing: true).composer == .listening)
    #expect(state(transcribing: true).composer == .transcribing)
    #expect(state().composer == .placeholder)
    #expect(state("  ").composer == .transcript)
    #expect(!state("  ").hasDraft)
    #expect(state("hi").hasDraft)
}

@Test func theButtonShowsTranscribingAheadOfStop() {
    #expect(state(ready: false, transcribing: true).recordButton == .waitingForModel)
    #expect(state(recording: true, transcribing: true).recordButton == .transcribing)
    #expect(state(recording: true).recordButton == .stop)
    #expect(state().recordButton == .start)
    #expect(state(ready: false).isRecordDisabled)
    #expect(state(transcribing: true).isRecordDisabled)
    #expect(!state(recording: true).isRecordDisabled)
}

@Test func warmingWinsTheStatusLineOverTheHost() {
    #expect(state(ready: false, transcribing: true, warming: true).status == .modelMissing)
    #expect(state(transcribing: true, warming: true).status == .loadingModel)
    #expect(state(recording: true, warming: true).status == .warming)
    #expect(state(transcribing: true).status == .transcribing)
    #expect(state(recording: true).status == .host)
}
