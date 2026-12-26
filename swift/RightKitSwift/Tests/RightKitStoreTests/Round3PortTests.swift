import Foundation
import Testing
@testable import RightKitStore

@Test func exportStateSharesAFileThenRemovesIt() throws {
    var state = TranscriptExportState()
    let withoutFile = state.finish(nil, failureMessage: "no")
    #expect(!withoutFile)
    #expect(state.error == "no" && !state.isSharing)
    let url = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    try Data("x".utf8).write(to: url)
    var ran = false
    let withFile = state.finish(url, failureMessage: "no") { ran = true }
    #expect(withFile)
    #expect(ran && state.isSharing && state.url == url)
    state.cleanUp()
    #expect(state.url == nil && !FileManager.default.fileExists(atPath: url.path))
}
