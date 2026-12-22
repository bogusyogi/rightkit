import Foundation
import Testing
@testable import RightKitStore

private struct Row: TranscriptHistoryItem {
    let id = UUID()
    let text: String
    var isReadOnly = false
}

@Test func historySearchSelectionAndDeletionRules() {
    let rows = [Row(text: "Café notes"), Row(text: "remote", isReadOnly: true), Row(text: "other")]
    #expect(TranscriptHistoryList.matching(rows, query: " cafe ").map(\.id) == [rows[0].id])
    #expect(TranscriptHistoryList.matching(rows, query: "  ").count == 3)
    #expect(TranscriptHistoryList.deletableIDs(rows) == [rows[0].id, rows[2].id])
    let all = TranscriptHistoryList.togglingAll([rows[0].id], in: [])
    #expect(TranscriptHistoryList.togglingAll([rows[0].id], in: all).isEmpty)
    #expect(TranscriptHistoryList.toggling(rows[0].id, in: all).isEmpty)
    #expect(TranscriptDeletionRequest.single(id: rows[0].id).count == 1)
    #expect(TranscriptHistoryList.newestText(in: rows, after: rows[0].id) == "")
    #expect(TranscriptHistoryList.newestText(in: rows, after: rows[1].id) == "Café notes")
    #expect(SetupStepRange(count: 5).clamp(9) == 4)
    #expect(SetupStepRange(count: 5).clamp(-1) == 0)
}
