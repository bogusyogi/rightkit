import Foundation
import XCTest
@testable import RightKitStore

final class WorkspaceBookmarksTests: XCTestCase {
    @MainActor
    func testRecordsNewestFirstAndKeepsAnEarlierName() throws {
        let suite = "rightkit.tests.workspaces.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let store = WorkspaceBookmarkStore(root: nil, legacyDefaults: defaults, bookmarksKey: "b", currentKey: "c", maxEntries: 2)
        store.record(root: "/a/", name: "First")
        store.record(root: "/b")
        store.record(root: "/a")
        XCTAssertEqual(store.bookmarks().map(\.root), ["/a", "/b"])
        XCTAssertEqual(store.bookmarks().first?.name, "First")
        store.record(root: "/c")
        XCTAssertEqual(store.bookmarks().map(\.root), ["/c", "/a"])
    }

    func testBlankTitleTakesTheDefaultAndBlankRootIsRefused() {
        XCTAssertEqual(WorkspaceSessionDraft(title: " ", workspaceRoot: "/a", defaultTitle: "New")?.title, "New")
        XCTAssertNil(WorkspaceSessionDraft(title: "t", workspaceRoot: "  ", defaultTitle: "New"))
    }

    @MainActor
    func testOnlyACreatedSessionBecomesTheCurrentWorkspace() async throws {
        let suite = "rightkit.tests.workspaces.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let history = WorkspaceBookmarkStore(root: nil, legacyDefaults: defaults, bookmarksKey: "b", currentKey: "c")
        let model = NewWorkspaceSessionModel(
            history: history, defaultTitle: "New", messages: .init(missingRoot: "missing", rejected: "rejected"))

        let blank = await model.create { _, _ in "id" }
        XCTAssertFalse(blank)
        XCTAssertEqual(model.errorMessage, "missing")

        model.root = "/a/"
        let refused = await model.create { _, _ in nil }
        XCTAssertFalse(refused)
        XCTAssertEqual(model.errorMessage, "rejected")
        XCTAssertNil(history.current())

        let created = await model.create { title, root in title == "New" && root == "/a" ? "id" : nil }
        XCTAssertTrue(created)
        XCTAssertEqual(history.current()?.root, "/a")
    }
}
