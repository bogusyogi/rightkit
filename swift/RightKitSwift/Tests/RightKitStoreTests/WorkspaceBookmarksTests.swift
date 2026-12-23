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
}
