#if os(macOS)
import XCTest
@testable import RightKitSystem

final class RightKitProcessLivenessTests: XCTestCase {
    func testNothingIsAliveWithoutProof() {
        let me = getpid()
        XCTAssertFalse(RightKitProcesses.isVerifiedAlive(pid: me, startedAt: nil, workingDirectory: nil))
        XCTAssertTrue(RightKitProcesses.isVerifiedAlive(
            pid: me, startedAt: nil, workingDirectory: RightKitProcesses.currentDirectory(of: me)))
        XCTAssertTrue(RightKitProcesses.isVerifiedAlive(
            pid: me, startedAt: RightKitProcesses.startTime(pid: me), workingDirectory: nil))
        XCTAssertFalse(RightKitProcesses.isVerifiedAlive(
            pid: me, startedAt: Date(timeIntervalSince1970: 0), workingDirectory: nil))
    }
}
#endif
