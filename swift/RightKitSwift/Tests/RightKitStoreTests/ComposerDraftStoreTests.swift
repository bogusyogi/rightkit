import XCTest
@testable import RightKitStore

private struct Memory: ComposerDraftPersisting {
    let directory: URL
    private func url(_ scope: ComposerDraftScope) -> URL { directory.appendingPathComponent(scope.sessionID) }
    func load(scope: ComposerDraftScope) -> String? { try? String(contentsOf: url(scope), encoding: .utf8) }
    func save(_ text: String, scope: ComposerDraftScope) {
        try? text.write(to: url(scope), atomically: true, encoding: .utf8)
    }
    func remove(scope: ComposerDraftScope) { try? FileManager.default.removeItem(at: url(scope)) }
}

final class ComposerDraftStoreTests: XCTestCase {
    func testBlankTextRemovesTheDraft() {
        let store = ComposerDraftStore(persistence: Memory(directory: FileManager.default.temporaryDirectory))
        let scope = ComposerDraftScope(daemonID: " d ", sessionID: " \(UUID().uuidString) ")
        XCTAssertEqual(scope.daemonID, "d")
        store.save("hello", scope: scope)
        XCTAssertEqual(store.load(scope: scope), "hello")
        store.save("  ", scope: scope)
        XCTAssertEqual(store.load(scope: scope), "")
    }

    func testOutboxWithoutARootHasNoQueue() {
        XCTAssertNil(MessageOutbox.queue(for: ComposerDraftScope(daemonID: "d", sessionID: "s"), root: nil))
    }
}
