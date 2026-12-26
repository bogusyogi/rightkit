import Foundation
import Testing
@testable import RightKitStore

private struct Refused: LocalizedError {
    var errorDescription: String? { "refused" }
}

@Test func onlyTheFirstTapClaimsASubmission() {
    var submission = OneShotSubmission()
    #expect(!submission.isSubmitting)
    let first = submission.claim()
    #expect(first)
    #expect(submission.isSubmitting)
    let second = submission.claim()
    #expect(!second)
}

@Test func aSecretFieldEmptiesOnceStoredAndKeepsItsTextWhenRefused() {
    var entry = SecretFieldEntry()
    entry.value = "key"
    entry.save { _ in throw Refused() }
    #expect(entry.value == "key")
    #expect(entry.errorMessage == "refused")
    var stored = ""
    entry.save { stored = $0 }
    #expect(stored == "key")
    #expect(entry.value.isEmpty)
    #expect(entry.errorMessage == nil)
}

@MainActor
@Test func ABlankRootStartsAtTheCurrentWorkspaceThenTheFirstUnrememberedOne() throws {
    let suite = "rightkit.tests.bookmarks.\(UUID().uuidString)"
    let defaults = try #require(UserDefaults(suiteName: suite))
    defer { defaults.removePersistentDomain(forName: suite) }
    let history = WorkspaceBookmarkStore(root: nil, legacyDefaults: defaults, bookmarksKey: "b", currentKey: "c")
    #expect(history.startingSelection("typed", offering: ["/a"]) == "typed")
    #expect(history.startingSelection("  ", offering: ["/a"]) == "/a")
    history.record(root: "/a")
    #expect(history.startingSelection("", offering: ["/a", "/b"]) == "/b")
    history.setCurrent(root: "/c")
    #expect(history.startingSelection("", offering: ["/a", "/b"]) == "/c")
}
