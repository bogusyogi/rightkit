import Foundation
import XCTest
@testable import RightKitCloudSync

@MainActor
final class PromptTemplateStoreTests: XCTestCase {
    private func store() throws -> PromptTemplateStore {
        let suite = "rightkit.tests.templates.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        addTeardownBlock { UserDefaults.standard.removePersistentDomain(forName: suite) }
        return PromptTemplateStore(defaultsKey: "t", tombstonesKey: "d", userDefaults: defaults)
    }

    func testAddNormalisesAndRefusesDuplicates() throws {
        let store = try store()
        XCTAssertEqual(store.add(command: " Ex Plain ", title: "T", body: "B")?.command, "explain")
        XCTAssertNil(store.add(command: "explain", title: "T", body: "B"))
        XCTAssertEqual(store.resolveSlashCommand("/EXPLAIN")?.title, "T")
    }

    func testSaveNeedsEveryFieldAndAFreeCommand() throws {
        let store = try store()
        XCTAssertEqual(store.save(command: "a", title: "T", body: " \n", editing: nil), .incomplete)
        XCTAssertEqual(store.save(command: "a", title: "T", body: "B", editing: nil), .saved)
        XCTAssertEqual(store.save(command: "A", title: "T", body: "B", editing: nil), .commandTaken)
        let saved = try XCTUnwrap(store.templates.first)
        XCTAssertEqual(store.save(command: "a", title: " ", body: "B", editing: saved), .incomplete)
        XCTAssertEqual(store.templates, [saved])
        store.remove(saved.id)
        XCTAssertEqual(store.save(command: "a", title: "T", body: "B", editing: saved), .refused)
    }

    func testRemoveAtOffsetsCountsWithinTheFilteredList() throws {
        let store = try store()
        for command in ["fix", "test", "tests"] { store.add(command: command, title: command, body: "B") }
        let shown = store.matching("test")
        store.remove(at: IndexSet(integer: 1), matching: "test")
        XCTAssertEqual(store.matching("test"), [shown[0]])
        XCTAssertEqual(store.templates.count, 2)
    }

    func testRemoveLeavesATombstoneThatBlocksARemoteUpsert() throws {
        let store = try store()
        let added = try XCTUnwrap(store.add(command: "a", title: "T", body: "B"))
        store.remove(added.id)
        store.applyRemote(upserts: [added], deletedIDs: [])
        XCTAssertEqual(store.templates, [])
        XCTAssertNotNil(store.tombstones[added.id])
    }
}
