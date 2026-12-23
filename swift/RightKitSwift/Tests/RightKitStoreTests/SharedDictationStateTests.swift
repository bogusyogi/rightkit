import XCTest
@testable import RightKitStore

final class SharedDictationStateTests: XCTestCase {
    private let now = Date(timeIntervalSince1970: 1_000_000)

    private func snapshot(_ phase: DictationPhase, age: TimeInterval = 0) -> DictationSnapshot {
        DictationSnapshot(sessionID: "s", phase: phase, updatedAt: now.addingTimeInterval(-age))
    }

    private func resolve(_ snapshot: DictationSnapshot, lease: AppGroupOwnerLease?) -> RecordingControlState {
        RecordingStateResolver.resolve(snapshot: snapshot, ownerLease: lease, leaseTTL: 30, now: now)
    }

    func testRecordingNeedsALiveMatchingLease() {
        let live = AppGroupOwnerLease(owner: "app", sessionID: "s", savedAt: now)
        let old = AppGroupOwnerLease(owner: "app", sessionID: "s", savedAt: now.addingTimeInterval(-31))
        XCTAssertEqual(resolve(snapshot(.recording), lease: live), .recording(sessionID: "s"))
        XCTAssertEqual(resolve(snapshot(.recording), lease: old), .idle)
        XCTAssertEqual(resolve(snapshot(.recording), lease: nil), .idle)
    }

    func testBusyPhasesExpire() {
        XCTAssertEqual(resolve(snapshot(.transcribing), lease: nil), .busy(sessionID: "s", phase: .transcribing))
        XCTAssertEqual(resolve(snapshot(.transcribing, age: 121), lease: nil), .idle)
    }

    func testInstallationIdentifierIsStable() {
        let defaults = UserDefaults(suiteName: NSTemporaryDirectory() + "rk-dictation-\(UUID().uuidString)")!
        let first = InstallationIdentifier.value(in: defaults, key: "id")
        XCTAssertEqual(InstallationIdentifier.value(in: defaults, key: "id"), first)
    }
}
