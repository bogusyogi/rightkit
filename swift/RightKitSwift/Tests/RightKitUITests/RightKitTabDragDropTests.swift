#if !os(watchOS)
import SwiftUI
import UniformTypeIdentifiers
import XCTest
@testable import RightKitUI

/// Which drops a tab takes, and which of its two callbacks each one reaches.
@MainActor
final class RightKitTabDragDropTests: XCTestCase {
    private func tab(_ id: String, movable: Bool = true,
                     onItem: @escaping @Sendable (String) -> Void = { _ in XCTFail("no item was dropped") },
                     onTab: @escaping @Sendable (String) -> Void = { _ in XCTFail("no tab was dropped") })
    -> RightKitTabDragDrop {
        RightKitTabDragDrop(id: id, movable: movable, itemType: .json, tabPrefix: "tab:",
                            onItem: onItem, onTab: onTab)
    }

    func testOnlyAMovableTabTakesOtherTabs() {
        XCTAssertEqual(tab("a").dropTypes, [.json, .plainText])
        XCTAssertEqual(tab("a", movable: false).dropTypes, [.json])
    }

    func testADroppedItemGivesItsID() async {
        let item = NSItemProvider()
        item.registerDataRepresentation(forTypeIdentifier: UTType.json.identifier, visibility: .all) { done in
            done(Data("thing".utf8), nil)
            return nil
        }
        let read = expectation(description: "item read")
        let target = tab("a", onItem: { id in
            XCTAssertEqual(id, "thing")
            read.fulfill()
        })
        XCTAssertTrue(target.drop([item]))
        await fulfillment(of: [read], timeout: 5)
    }

    func testADraggedTabGivesItsIDToTheTabItLandsOn() async {
        let read = expectation(description: "tab read")
        let target = tab("b", onTab: { id in
            XCTAssertEqual(id, "a")
            read.fulfill()
        })
        XCTAssertTrue(target.drop([tab("a").dragProvider()]))
        await fulfillment(of: [read], timeout: 5)
    }

    func testAnEmptyDropIsRefused() {
        XCTAssertFalse(tab("a").drop([]))
    }
}
#endif
