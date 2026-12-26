import Foundation
import Testing
@testable import RightKitStore

private struct Row: TranscriptHistoryItem {
    let id = UUID()
    let text: String
    var isReadOnly = false
}

@Test func onlyANewTranscriptIsAnnounced() {
    let start = Date(timeIntervalSince1970: 1_000)
    func row(_ id: UUID = UUID(), text: String, at seconds: TimeInterval) -> TranscriptRow {
        TranscriptRow(id: id, text: text, createdAt: start.addingTimeInterval(seconds), source: .iPhone, engine: "test")
    }
    let old = row(text: "old", at: -60)
    var watch = NewTranscriptWatch(since: start)
    let empty = watch.arrived(in: [])
    #expect(!empty)
    let loading = watch.arrived(in: [old])
    #expect(!loading, "history loading is not a new transcript")
    let id = UUID()
    let new = row(id, text: "new", at: 5)
    let added = watch.arrived(in: [new, old])
    #expect(added)
    let edited = watch.arrived(in: [row(id, text: "edited", at: 5), old])
    #expect(!edited)
    let reloaded = watch.arrived(in: [row(id, text: "reloaded", at: 6), old])
    #expect(!reloaded)
    let deleted = watch.arrived(in: [old])
    #expect(!deleted, "a deletion is not a new transcript")
    let next = watch.arrived(in: [row(text: "next", at: 9), old])
    #expect(next)
}

@Test func aRecordingMadeBeforeLaunchIsAnnouncedWhenItArrivesAboveTheHistory() {
    let start = Date()
    func row(at seconds: TimeInterval) -> TranscriptRow {
        TranscriptRow(id: UUID(), text: "row", createdAt: start.addingTimeInterval(seconds), source: .iPhone, engine: "test")
    }
    let old = row(at: -60)
    var watch = NewTranscriptWatch(since: start)
    let loading = watch.arrived(in: [old])
    #expect(!loading)
    let added = watch.arrived(in: [row(at: -30), old])
    #expect(added)
    let deleted = watch.arrived(in: [old])
    #expect(!deleted, "deleting it is not a new transcript")
}

@Test func aChangedFilterDropsTheSelection() {
    var selection = TranscriptSelection()
    selection.toggleMode()
    selection.toggleAll([UUID()])
    selection.filterChanged(from: ["phone"], to: ["phone"])
    #expect(selection.isSelecting && !selection.ids.isEmpty)
    selection.filterChanged(from: ["phone"], to: [String]())
    #expect(!selection.isSelecting && selection.ids.isEmpty)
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

@Test func aConfirmedDeletionEndsSelectionAndAnEmptyOneDoesNothing() {
    var selection = TranscriptSelection()
    let row = Row(text: "one")
    selection.toggleMode()
    selection.tap(row)
    var calls: [(Set<UUID>, String)] = []
    selection.delete(.selected(ids: [])) { calls.append(($0, $1)) }
    #expect(calls.isEmpty)
    #expect(selection.isSelecting)
    #expect(selection.ids == [row.id])

    let request = TranscriptDeletionRequest.selected(ids: selection.ids)
    selection.delete(request) { calls.append(($0, $1)) }
    #expect(calls.map(\.0) == [[row.id]])
    #expect(calls.map(\.1) == [request.traceSource])
    #expect(!selection.isSelecting)
    #expect(selection.ids.isEmpty)
}

@Test func aRowOffersSwipeToDeleteOnlyWhenItCanBeDeleted() {
    #expect(TranscriptHistoryList.allowsSwipeDelete(Row(text: "", isReadOnly: false), isSelecting: false))
    #expect(!TranscriptHistoryList.allowsSwipeDelete(Row(text: "", isReadOnly: true), isSelecting: false))
    #expect(!TranscriptHistoryList.allowsSwipeDelete(Row(text: "", isReadOnly: false), isSelecting: true))
}

@Test func anEditorClosesOnlyAfterASuccessfulSave() {
    var saved: [String] = []
    #expect(TranscriptHistoryList.closesEditor(saving: "new") { saved.append($0); return true })
    #expect(!TranscriptHistoryList.closesEditor(saving: "lost") { saved.append($0); return false })
    #expect(!TranscriptHistoryList.closesEditor(saving: nil) { saved.append($0); return true })
    #expect(saved == ["new", "lost"])
}
