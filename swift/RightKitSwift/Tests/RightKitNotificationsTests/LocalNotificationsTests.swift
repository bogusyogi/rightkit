import Foundation
import UserNotifications
import XCTest
@testable import RightKitNotifications

private actor RecordingCenter: LocalNotificationCenter {
    let status: UNAuthorizationStatus
    private(set) var authorizationRequests = 0
    private(set) var added: [String] = []

    init(status: UNAuthorizationStatus) { self.status = status }

    func requestAuthorization(options: UNAuthorizationOptions) async throws -> Bool {
        authorizationRequests += 1
        return true
    }

    // The request is not Sendable, so only its identifier crosses into the actor.
    nonisolated func add(_ request: UNNotificationRequest) async throws { await record(request.identifier) }

    private func record(_ identifier: String) { added.append(identifier) }

    func authorizationStatus() async -> UNAuthorizationStatus { status }
}

final class LocalNotificationsTests: XCTestCase {
    func testAsksOnceThenReportsStatus() async {
        let center = RecordingCenter(status: .denied)
        let poster = LocalNotificationPoster(center: center)
        let first = await poster.requestAuthorizationIfNeeded()
        let second = await poster.requestAuthorizationIfNeeded()
        XCTAssertTrue(first)
        XCTAssertFalse(second)
        let requests = await center.authorizationRequests
        XCTAssertEqual(requests, 1)
    }

    func testPostsOnlyWhenAuthorized() async {
        let denied = RecordingCenter(status: .denied)
        await LocalNotificationPoster(center: denied).post(identifier: "a", title: "t", body: "b")
        let none = await denied.added
        XCTAssertEqual(none, [])
        let allowed = RecordingCenter(status: .authorized)
        await LocalNotificationPoster(center: allowed).post(identifier: "a", title: "t", body: "b")
        let one = await allowed.added
        XCTAssertEqual(one, ["a"])
    }

    func testARepeatedSessionAlertKeepsItsIdentifier() async {
        let center = RecordingCenter(status: .authorized)
        let poster = LocalNotificationPoster(center: center)
        await poster.post(.needsInput, session: "s", title: "t", body: "b")
        await poster.post(.needsInput, session: "s", title: "t", body: "c")
        await poster.post(.turnCompleted, session: "s", title: "t", body: "b")
        let added = await center.added
        XCTAssertEqual(
            added, ["local-session-s-needs-input", "local-session-s-needs-input", "local-session-s-completed"])
    }
}
