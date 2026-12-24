#if os(macOS)
import XCTest

@testable import RightKitSystem

@MainActor
final class RightKitLoginItemMonitorTests: XCTestCase {
    func testAnAwaitedApprovalIsFollowedUntilItIsSettled() async throws {
        let status = StatusBox(.requiresApproval)
        var urgent: [Bool] = []
        let monitor = RightKitLoginItemMonitor(
            every: 0.01, read: { status.value }, viewed: { true }, changed: { urgent.append($0) })
        monitor.followApproval()
        for _ in 0..<500 where urgent.isEmpty { try await Task.sleep(nanoseconds: 10_000_000) }
        XCTAssertEqual(urgent.first, false)
        status.value = .enabled
        for _ in 0..<500 where urgent.last != true { try await Task.sleep(nanoseconds: 10_000_000) }
        XCTAssertEqual(urgent.last, true)
        let settled = urgent.count
        try await Task.sleep(nanoseconds: 100_000_000)
        XCTAssertEqual(urgent.count, settled)
        XCTAssertEqual(monitor.state, "enabled")
    }

    func testOnlyAnAwaitedApprovalIsFollowedAndStopEndsIt() async throws {
        let status = StatusBox(.notRegistered)
        var readings = 0
        let monitor = RightKitLoginItemMonitor(
            every: 0.01, read: { status.value }, viewed: { true }, changed: { _ in readings += 1 })
        monitor.followApproval()
        try await Task.sleep(nanoseconds: 100_000_000)
        XCTAssertEqual(readings, 0)
        status.value = .requiresApproval
        XCTAssertEqual(monitor.state, "notRegistered")
        monitor.forget()
        XCTAssertEqual(monitor.state, "requiresApproval")
        monitor.followApproval()
        monitor.stop()
        try await Task.sleep(nanoseconds: 100_000_000)
        XCTAssertEqual(readings, 0)
    }
}

/// The status the monitor reads, which it does off the main thread.
private final class StatusBox: @unchecked Sendable {
    private let lock = NSLock()
    private var held: RightKitLoginItemStatus

    init(_ status: RightKitLoginItemStatus) { held = status }

    var value: RightKitLoginItemStatus {
        get { lock.withLock { held } }
        set { lock.withLock { held = newValue } }
    }
}
#endif
