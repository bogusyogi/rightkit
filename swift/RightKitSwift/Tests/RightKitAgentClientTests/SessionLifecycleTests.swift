import Foundation
import XCTest
@testable import RightKitAgentClient

final class SessionLifecycleTests: XCTestCase {
    func testRetryDelayDoublesUpToTheMaximum() {
        XCTAssertEqual(SessionLifecycleTiming.nextRetryDelay(after: 0), 1)
        XCTAssertEqual(SessionLifecycleTiming.nextRetryDelay(after: 4), 8)
        XCTAssertEqual(SessionLifecycleTiming.nextRetryDelay(after: 15), 15)
    }

    func testBackgroundLingerIsBounded() {
        XCTAssertEqual(SessionLifecycleTiming.boundedBackgroundLinger(-1), 0)
        XCTAssertEqual(SessionLifecycleTiming.boundedBackgroundLinger(90), 25)
    }

    func testOnlyCredentialStatusesAreUnauthorized() {
        XCTAssertTrue(SessionLifecycleFailure.isUnauthorized(DaemonError.http(status: 403, body: "")))
        XCTAssertFalse(SessionLifecycleFailure.isUnauthorized(DaemonError.http(status: 500, body: "")))
        XCTAssertTrue(SessionLifecycleFailure.isCancellation(DaemonError.cancelled))
    }
}
