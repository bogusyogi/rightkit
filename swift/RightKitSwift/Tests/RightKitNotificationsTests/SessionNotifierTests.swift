import Foundation
import UserNotifications
import XCTest
@testable import RightKitNotifications

private actor ContentCenter: LocalNotificationCenter {
    private(set) var posted: [[String]] = []

    func requestAuthorization(options: UNAuthorizationOptions) async throws -> Bool { true }

    // The request is not Sendable, so only its texts cross into the actor.
    nonisolated func add(_ request: UNNotificationRequest) async throws {
        await record([request.identifier, request.content.title, request.content.body])
    }

    private func record(_ texts: [String]) { posted.append(texts) }

    func authorizationStatus() async -> UNAuthorizationStatus { .authorized }
}

final class SessionNotifierTests: XCTestCase {
    func testEachKindTakesItsTitleAndTheSessionNameIsTheBody() async {
        let center = ContentCenter()
        let notifier = SessionNotifier(
            needsInputTitle: "input", turnCompletedTitle: "done", poster: LocalNotificationPoster(center: center))
        await notifier.notify(session: "s", name: "Fix it", kind: .needsInput)
        await notifier.notify(session: "s", name: "Fix it", kind: .turnCompleted)
        let posted = await center.posted
        XCTAssertEqual(posted, [
            ["local-session-s-needs-input", "input", "Fix it"],
            ["local-session-s-completed", "done", "Fix it"],
        ])
    }
}
