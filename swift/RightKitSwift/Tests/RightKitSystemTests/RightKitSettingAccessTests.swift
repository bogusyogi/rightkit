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

    func testAnIdOrTheFallback() {
        let box = Box()
        let chosen = RightKitSettingAccess<Box>.idOr(
            "any", get: { $0.names.first }, set: { $0.names = $1.map { [$0] } ?? [] })
        XCTAssertEqual(chosen.get(box) as? String, "any")
        XCTAssertFalse(chosen.set(box, 1))
        XCTAssertTrue(chosen.set(box, "7"))
        XCTAssertEqual(chosen.get(box) as? String, "7")
        XCTAssertTrue(chosen.set(box, "any"))
        XCTAssertTrue(box.names.isEmpty)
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
