import Foundation
import Testing
@testable import RightKitSpeech

@MainActor @Test func meteredPathNeverDownloadsWithoutConsent() async {
    var asked = 0
    var started: [Bool] = []
    await ModelDownloadConsent.request(isMetered: { true }, askConsent: { asked += 1 }, proceed: { started.append($0) })
    #expect(asked == 1)
    #expect(started.isEmpty)
    await ModelDownloadConsent.request(isMetered: { false }, askConsent: { asked += 1 }, proceed: { started.append($0) })
    #expect(asked == 1)
    #expect(started == [false])
    #expect(ModelPhase.downloaded.choiceContinuation == .finish)
    #expect(ModelPhase.missing.choiceContinuation == .download)
}

@Test func keywordCutKeepsAudioWhenTheTimestampIsImplausible() {
    let cut = KeywordCommandAudioCut.resolve(samples: [0, 0], wakeStartSample: 5, speechStartSample: nil)
    #expect(cut.cutAt == 2)
    #expect(cut.source == "implausible_timestamp")
}
