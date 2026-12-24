import Foundation
import XCTest

@testable import RightKitMemoryClient

final class MemoryRulesTests: XCTestCase {
    private let values = MemoryValueText(none: "-", limit: 240)

    private func decode<T: Decodable>(_ type: T.Type, _ json: String) throws -> T {
        try JSONDecoder().decode(type, from: Data(json.utf8))
    }

    func testValueText() {
        XCTAssertEqual(values.text(nil), "-")
        XCTAssertEqual(values.text(.string("")), "-")
        XCTAssertEqual(values.text(.array([.string(String(repeating: "a", count: 300))])).count, 241)
        XCTAssertEqual(values.model(.object(["state": .string("on"), "reason": .string("")])), "on")
        XCTAssertEqual(values.model(.object(["state": .string("on"), "reason": .string("why")])), "on: why")
        XCTAssertEqual(values.uptime(3_660), "1h 1m")
        XCTAssertEqual(values.uptime(61), "1m 1s")
        XCTAssertEqual(values.counts(["b": 2, "a": 1]), "a 1, b 2")
        XCTAssertEqual(values.counts([:]), "-")
    }

    func testSensorReadingAndCompleteness() throws {
        guard case .noResident = try decode(MemoryRoot.self, "{\"root\":\"r\"}").sensorReading else {
            return XCTFail("no resident")
        }
        let idle = "{\"root\":\"r\",\"sensors\":{\"resident\":true,\"keys\":[],\"compileControl\":\"c\"}}"
        guard case .notRun(let control) = try decode(MemoryRoot.self, idle).sensorReading, control == "c" else {
            return XCTFail("not run")
        }
        XCTAssertTrue(try decode(MemoryProject.self, "{\"complete\":true}").isComplete)
        XCTAssertFalse(try decode(MemoryProject.self, "{\"complete\":\"true\"}").isComplete)
    }

    func testReviewTitleAndApprovedCount() throws {
        let item = try decode(MemoryReviewItem.self, "{\"id\":\"i\",\"content\":\"c\",\"name\":\"\"}")
        XCTAssertEqual(item.title(values), "i")
        let list = try decode(
            MemoryReviewList.self, "{\"available\":true,\"total\":0,\"keep\":2,\"correct\":1,\"items\":[]}")
        XCTAssertEqual(list.approved, 3)
    }

    func testProfileStandingAndAreas() throws {
        func entry(_ area: String, _ state: String) -> String {
            "{\"id\":\"\(area)\(state)\",\"area\":\"\(area)\",\"key\":\"k\",\"value\":\"v\",\"source\":\"s\","
                + "\"sourceRef\":\"r\",\"state\":\"\(state)\",\"history\":[]}"
        }
        let entries = [entry("work", "confirmed"), entry("home", "stale"), entry("work", "new")]
        let list = try decode(
            ProfileList.self,
            "{\"entries\":[\(entries.joined(separator: ","))],\"proposals\":[],\"switches\":{\"health\":false,\"money\":false}}")
        XCTAssertEqual(list.entriesByArea.map(\.area), ["home", "work"])
        XCTAssertEqual(list.entries.map(\.standing), [.confirmed, .stale, .other])
    }
}
