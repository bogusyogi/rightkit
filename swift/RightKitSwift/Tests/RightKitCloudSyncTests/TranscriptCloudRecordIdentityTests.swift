import XCTest
@testable import RightKitCloudSync

final class TranscriptCloudRecordIdentityTests: XCTestCase {
    func testUUIDAndPrefixedRecordNamesKeepTheirIdentity() {
        let id = UUID()
        XCTAssertEqual(TranscriptCloudRecordIdentity.logicalID(id.uuidString, namespace: "n\0"), id)
        XCTAssertEqual(TranscriptCloudRecordIdentity.logicalID("cloudkit-\(id.uuidString)", namespace: "n\0"), id)
    }

    func testForeignRecordNamesDeriveAStableNamespacedID() {
        let first = TranscriptCloudRecordIdentity.logicalID("legacy", namespace: "a\0")
        XCTAssertEqual(first, TranscriptCloudRecordIdentity.logicalID("legacy", namespace: "a\0"))
        XCTAssertNotEqual(first, TranscriptCloudRecordIdentity.logicalID("legacy", namespace: "b\0"))
    }
}
