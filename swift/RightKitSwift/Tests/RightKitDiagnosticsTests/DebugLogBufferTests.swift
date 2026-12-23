import Foundation
import XCTest
@testable import RightKitDiagnostics

final class DebugLogBufferTests: XCTestCase {
    @MainActor
    func testKeepsTheNewestEntriesAndFiltersByLevel() {
        let log = DebugLogBuffer(capacity: 2)
        log.log("a", level: .error)
        log.log("b", level: .debug)
        log.log("c", level: .warn)
        XCTAssertEqual(log.entries.map(\.message), ["b", "c"])
        XCTAssertEqual(log.filtered(minLevel: .warn).map(\.message), ["c"])
    }

    func testInstallIdentityIsStable() throws {
        let suite = "rightkit.tests.identity.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let first = StoredInstallIdentity.current(key: "id", userDefaults: defaults)
        XCTAssertEqual(StoredInstallIdentity.current(key: "id", userDefaults: defaults), first)
    }
}
