#if os(macOS)
import Combine
import XCTest
@testable import RightKitAgentSessions

final class ActivityWatchingTests: XCTestCase {
    @MainActor
    private final class Monitor: RightKitAgentActivityMonitor {
        var sessions: [RightKitAgentSession] = []
        var sessionsPublisher: AnyPublisher<[RightKitAgentSession], Never> {
            Empty<[RightKitAgentSession], Never>().eraseToAnyPublisher()
        }
        var calls: [String] = []
        func start() { calls.append("start") }
        func stop() { calls.append("stop") }
    }

    @MainActor
    func testMonitorsRunOnlyWhileWatchingIsOn() {
        let monitor = Monitor()
        var handed: [String] = []
        let coordinator = RightKitAgentActivityCoordinator(
            monitors: ["a": monitor], onSessions: { id, _ in handed.append(id) })

        coordinator.setEnabled(["a"], watching: false)
        XCTAssertEqual(monitor.calls, [])
        coordinator.setEnabled(["a"], watching: true)
        XCTAssertEqual(coordinator.activeIDs, ["a"])
        coordinator.setEnabled(["a"], watching: false)
        XCTAssertEqual(monitor.calls, ["start", "stop"])
        XCTAssertEqual(coordinator.activeIDs, [])
        XCTAssertEqual(handed, ["a"])
    }
}
#endif
