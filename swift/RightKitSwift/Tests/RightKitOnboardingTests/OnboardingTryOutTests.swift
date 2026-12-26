#if !os(watchOS) // RightKitSpeech is iOS/macOS
import Foundation
import RightKitStore
import Testing
@testable import RightKitOnboarding

private struct Take: TranscriptHistoryItem {
    let id = UUID()
    let text: String
    var isReadOnly = false
}

@Test func theTryOutShowsOnlyATranscriptMadeSinceItsBaseline() {
    var tryOut = OnboardingTryOut()
    let old = Take(text: "old")
    tryOut.reset(in: [old])
    #expect(tryOut.text(in: [old]) == "")
    let new = Take(text: "new")
    #expect(tryOut.text(in: [new, old]) == "new")
    tryOut.reset(in: [new, old])
    #expect(tryOut.text(in: [new, old]) == "")
}
#endif
