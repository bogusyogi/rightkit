import XCTest
import RightKitSystem

private final class Box {
    var on = false
    var size = 5
    var names: [String] = []
}

final class RightKitSettingAccessTests: XCTestCase {
    func testWrongTypesAreRefusedAndCountsAreClamped() {
        let box = Box()
        let on = RightKitSettingAccess<Box>.bool(\.on)
        XCTAssertFalse(on.set(box, "true"))
        XCTAssertTrue(on.set(box, true))
        let size = RightKitSettingAccess<Box>.count(\.size, 1...10)
        XCTAssertTrue(size.set(box, 99))
        XCTAssertEqual(box.size, 10)
        let names = RightKitSettingAccess<Box>.stringList(\.names)
        XCTAssertTrue(names.set(box, ["a", "b", "a"]))
        XCTAssertEqual(box.names, ["a", "b"])
    }

    func testLoosening() {
        let order: [Any] = ["deny", "ask", "allow"]
        XCTAssertFalse(RightKitSettingChange.loosens(wanted: "deny", current: "allow", order: order))
        XCTAssertTrue(RightKitSettingChange.loosens(wanted: "allow", current: "ask", order: order))
        XCTAssertFalse(RightKitSettingChange.loosens(wanted: "ask", current: "allow", order: order))
        XCTAssertTrue(RightKitSettingChange.loosens(wanted: "other", current: "ask", order: order))
        XCTAssertTrue(RightKitSettingChange.loosens(wanted: ["a"], current: ["a", "b"], order: []))
        XCTAssertFalse(RightKitSettingChange.loosens(wanted: ["a", "b"], current: ["a"], order: []))
        XCTAssertTrue(RightKitSettingChange.loosens(wanted: nil, current: "ask", order: order))
    }
}
