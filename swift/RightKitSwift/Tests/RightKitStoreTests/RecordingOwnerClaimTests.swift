import Foundation
import XCTest
@testable import RightKitStore

final class RecordingOwnerClaimTests: XCTestCase {
    func testAnotherOwnerIsRefusedUntilRelease() throws {
        let suite = NSTemporaryDirectory() + "owner-claim-\(UUID().uuidString)"
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(suite, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer {
            defaults.removePersistentDomain(forName: suite)
            try? FileManager.default.removeItem(at: directory)
        }
        let configuration = AppGroupConfiguration(groupID: suite, lockDirectory: directory, defaultsOverride: defaults)
        let first = RecordingOwnerClaim(configuration: configuration, ttl: 30, owner: "a#1")
        let second = RecordingOwnerClaim(configuration: configuration, ttl: 30, owner: "b#\(ProcessInfo.processInfo.processIdentifier)")

        try first.claim(sessionID: "s1")
        XCTAssertThrowsError(try second.claim(sessionID: "s2")) {
            XCTAssertEqual($0 as? RecordingOwnerClaimError, .heldByAnotherOwner("a#1"))
        }
        second.release()
        XCTAssertNoThrow(try first.claim(sessionID: "s1"))
        first.release()
        XCTAssertNoThrow(try second.claim(sessionID: "s2"))
    }
}
