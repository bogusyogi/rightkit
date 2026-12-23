import Foundation
import Testing
@testable import RightKitStore

@Test func appGroupEventsKeepTheirLogNames() {
    let id = UUID()
    let events: [AppGroupEvent] = [
        .lockOpenFallback(errno: 1), .lockAcquireFailed(reason: "r", errno: 2, waitedMilliseconds: 3),
        .lockTimeout(waitedMilliseconds: 4), .commandSubmitFailed(requestID: id),
        .commandAcknowledgeFailed(requestIDs: [id, id]), .persistenceFailed(key: "k"),
    ]
    #expect(events.map(\.traceRecord.name) == [
        "app_group_lock_open_fallback", "app_group_lock_acquire_failed", "app_group_lock_timeout",
        "dictation_command_submit_failed", "dictation_command_acknowledge_failed", "app_group_persistence_failed",
    ])
    #expect(events[4].traceRecord.fields["request_ids"] as? String == "\(id.uuidString),\(id.uuidString)")
}

@Test func exportStateSharesAFileThenRemovesIt() throws {
    var state = TranscriptExportState()
    #expect(!state.finish(nil, failureMessage: "no"))
    #expect(state.error == "no" && !state.isSharing)
    let url = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    try Data("x".utf8).write(to: url)
    var ran = false
    #expect(state.finish(url, failureMessage: "no") { ran = true })
    #expect(ran && state.isSharing && state.url == url)
    state.cleanUp()
    #expect(state.url == nil && !FileManager.default.fileExists(atPath: url.path))
}
