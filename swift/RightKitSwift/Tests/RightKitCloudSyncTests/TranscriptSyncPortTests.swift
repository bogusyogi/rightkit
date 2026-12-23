import Foundation
import Testing
@testable import RightKitCloudSync

@Test func toggleAndDeletionNotices() {
    var text = AppleSyncStatusText()
    text.syncMessage = "offline"
    text.applyToggle(conflictCount: 2) { "\($0) differ" }
    #expect(text.conflictMessage == "2 differ")
    #expect(text.syncMessage == "offline")
    text.applyToggle(conflictCount: 0) { "\($0) differ" }
    #expect(text.conflictMessage == "")
    text.applyToggle(conflictCount: nil) { "\($0) differ" }
    #expect(text == AppleSyncStatusText())
    #expect(TranscriptDeletionSync(.ready) == .synced)
    #expect(TranscriptDeletionSync(.disabled) == .localOnly)
    #expect(TranscriptDeletionSync(.unavailable("x")) == .pending)
}

@Test func statusesRoundTrip() {
    for status in [TranscriptCloudSyncStatus.disabled, .unavailable("why"), .ready] {
        #expect(TranscriptCloudSyncStatus(SyncStatus(status)) == status)
    }
}

@Test func completionRunsOnce() {
    var values: [Int] = []
    let once = OnceOnlyCompletion<Int> { values.append($0) }
    once.finish(1)
    once.finish(2)
    #expect(values == [1])
}
