import XCTest
@testable import RightKitMeshClient

final class ComputerRulesTests: XCTestCase {
    private func shortName(_ name: String, _ platform: Platform = .mac, alias: String? = nil) -> String {
        Peer(id: "p", name: name, platform: platform, online: true, alias: alias)
            .shortName(knownHosts: ["mac-mini": "Mac mini"])
    }

    func testShortNames() {
        XCTAssertEqual(shortName("Jo-Laptop.local"), "Jo Laptop")
        XCTAssertEqual(shortName("Jo-Laptop.local", alias: " Work "), "Work")
        XCTAssertEqual(shortName("Jo-Laptop.local", alias: " "), "Jo Laptop")
        XCTAssertEqual(shortName("Jos-Mac-Mini.local"), "Mac mini")
        XCTAssertEqual(shortName("DESK-1.corp.example", .windows), "DESK-1")
    }

    func testUsageLine() throws {
        let usage = try JSONDecoder().decode(ClaudeAccountUsage.self, from: Data(
            #"{"id":"a","label":"Work","limits":[{"label":"5h","used_percent":12.6},{"label":"week"}],"age_seconds":150}"#.utf8))
        XCTAssertTrue(usage.line(noReading: "none") { " (\($0) min)" }.hasPrefix("Work: 5h 13%"))
    }

    func testPairingInput() {
        XCTAssertEqual(PairingInput.number("12 34-567890"), "12345678")
        XCTAssertFalse(PairingInput.isComplete("1234567"))
        XCTAssertTrue(PairingInput.isComplete("12345678"))
        XCTAssertNil(PairingInput.code(" \n"))
        XCTAssertEqual(PairingInput.code(" x \n"), "x")
    }

    func testPastedTextSize() {
        XCTAssertEqual(SendJob.size(of: "ab").characters, 2)
        XCTAssertNil(SendJob.size(of: "ab\n\n").lines)
        XCTAssertEqual(SendJob.size(of: "a\n\nb").lines, 2)
    }

    func testHarnessNames() {
        XCTAssertEqual(Harness(kind: "CODEX").displayName, "Codex")
        XCTAssertEqual(Harness(kind: "newTool").displayName, "Newtool")
        XCTAssertEqual(Harness(kind: "").displayName, "")
    }

    private enum Preferences: ChatPreferences {
        static let filterKeyPrefix = "test.filter.\(UUID().uuidString)."
    }

    func testChatPreferences() {
        let key = Preferences.filterKeyPrefix + "switch"
        defer { UserDefaults.standard.removeObject(forKey: key) }
        XCTAssertTrue(Preferences.isOn(key))
        UserDefaults.standard.set(false, forKey: key)
        XCTAssertFalse(Preferences.isOn(key))

        Preferences.setFilter("codex", for: "p")
        XCTAssertEqual(Preferences.filter(for: "p"), "codex")
        XCTAssertNil(Preferences.filter(for: "q"))
        Preferences.setFilter(nil, for: "p")
        XCTAssertNil(Preferences.filter(for: "p"))
    }
}
