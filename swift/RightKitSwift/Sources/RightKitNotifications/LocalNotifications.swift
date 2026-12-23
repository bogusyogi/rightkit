import Foundation
import UserNotifications

public protocol LocalNotificationCenter: Sendable {
    func requestAuthorization(options: UNAuthorizationOptions) async throws -> Bool
    func add(_ request: UNNotificationRequest) async throws
    func authorizationStatus() async -> UNAuthorizationStatus
}

extension UNUserNotificationCenter: LocalNotificationCenter {
    public func authorizationStatus() async -> UNAuthorizationStatus {
        await notificationSettings().authorizationStatus
    }
}

/// Asks for notification permission once and posts immediate local notifications. The host supplies all wording.
public actor LocalNotificationPoster {
    private let center: any LocalNotificationCenter
    private var didRequestAuthorization = false

    public init(center: any LocalNotificationCenter = UNUserNotificationCenter.current()) {
        self.center = center
    }

    @discardableResult
    public func requestAuthorizationIfNeeded() async -> Bool {
        guard !didRequestAuthorization else {
            return await center.authorizationStatus() == .authorized
        }
        didRequestAuthorization = true
        return (try? await center.requestAuthorization(options: [.alert, .sound, .badge])) ?? false
    }

    /// Posts with the default sound. Does nothing unless the user has authorized notifications.
    public func post(identifier: String, title: String, body: String, userInfo: [String: String] = [:]) async {
        guard await center.authorizationStatus() == .authorized else { return }

        let content = UNMutableNotificationContent()
        content.title = title
        content.body = body
        content.sound = .default
        content.userInfo = userInfo

        let request = UNNotificationRequest(identifier: identifier, content: content, trigger: nil)
        try? await center.add(request)
    }
}

/// Why a session asks for attention.
public enum SessionNotificationKind: String, Sendable {
    case turnCompleted = "completed"
    case needsInput = "needs-input"

    /// One per session and kind, so a repeat replaces the earlier alert.
    public func identifier(session: String) -> String { "local-session-\(session)-\(rawValue)" }
}

extension LocalNotificationPoster {
    /// The `userInfo` key naming the session a tap should open.
    public static let sessionKey = "sessionId"

    public func post(_ kind: SessionNotificationKind, session: String, title: String, body: String) async {
        await post(
            identifier: kind.identifier(session: session), title: title, body: body,
            userInfo: [Self.sessionKey: session])
    }
}

/// Shows a banner with sound while the app is in the foreground.
public final class ForegroundBannerPresenter: NSObject, UNUserNotificationCenterDelegate, Sendable {
    public static let shared = ForegroundBannerPresenter()

    public func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        willPresent notification: UNNotification
    ) async -> UNNotificationPresentationOptions {
        [.banner, .sound]
    }
}
