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

    func testRemoveLeavesATombstoneThatBlocksARemoteUpsert() throws {
        let store = try store()
        let added = try XCTUnwrap(store.add(command: "a", title: "T", body: "B"))
        store.remove(added.id)
        store.applyRemote(upserts: [added], deletedIDs: [])
        XCTAssertEqual(store.templates, [])
        XCTAssertNotNil(store.tombstones[added.id])
    }
}
