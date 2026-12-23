import Foundation
import XCTest
@testable import RightKitAudio

final class RecordingSessionAdaptersTests: XCTestCase {
    func testRecoveryWithNoJournalSavesNothing() async {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("journal-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: root) }
        let store = RecordingCheckpointStore(root: root)
        let url = await store.recoverInterrupted(excluding: [], into: SavedAudioStore(root: root))
        XCTAssertNil(url)
    }

#if os(iOS)
    func testErrorPolicyFollowsTheRecoveryRules() {
        let policy = RecordingSessionErrorPolicy.captureRecovery
        XCTAssertEqual(policy.activationFailureCodes.count, 3)
        XCTAssertEqual(policy.cannotInterruptOthersCode, CaptureRecoveryRules.cannotInterruptOthersCode)
        XCTAssertTrue(policy.isRetryable(NSError(domain: "x", code: CaptureRecoveryRules.routeSettlingCode)))
    }
#endif
}
