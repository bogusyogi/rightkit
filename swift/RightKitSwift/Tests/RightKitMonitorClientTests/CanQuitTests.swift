import Foundation
import XCTest
@testable import RightKitMonitorClient

final class CanQuitTests: XCTestCase {
    private func process(name: String = "editor", canAct: Bool = true, refusal: String? = nil) throws -> MonProcess {
        var fields: [String: Any] = [
            "key": "k", "name": name, "lead": ["pid": 1, "startTime": 1], "cpuUsagePercent": 0,
            "memoryBytes": 0, "members": [], "canAct": canAct,
        ]
        fields["refusal"] = refusal
        return try JSONDecoder().decode(MonProcess.self, from: JSONSerialization.data(withJSONObject: fields))
    }

    func testQuitNeedsAnActionableProcessThatIsNotSystem() throws {
        XCTAssertTrue(MonProcessRules.canQuit(try process()))
        XCTAssertFalse(MonProcessRules.canQuit(try process(canAct: false)))
        XCTAssertFalse(MonProcessRules.canQuit(try process(refusal: "no")))
        XCTAssertFalse(MonProcessRules.canQuit(try process(), extraProtectedNames: ["editor"]))
    }
}
