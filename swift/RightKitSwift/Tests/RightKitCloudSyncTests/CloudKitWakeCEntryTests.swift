#if os(macOS) && canImport(CloudKit) && canImport(AppKit)
import XCTest
@testable import RightKitCloudSync

nonisolated(unsafe) private var received: [Int32] = []

final class CloudKitWakeCEntryTests: XCTestCase {
    func testTheCallbackReceivesTheWireNumbers() throws {
        received = []
        let observer = try XCTUnwrap(CloudKitWakeCEntry.observer(for: { received.append($0) }))
        observer(.remoteChange)
        observer(.lifecycleRecovery)
        XCTAssertEqual(received, [1, 2])
        XCTAssertNil(CloudKitWakeCEntry.observer(for: nil))
    }
}
#endif
