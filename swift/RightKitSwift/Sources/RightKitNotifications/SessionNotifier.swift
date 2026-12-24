import Foundation

/// Session alerts with the host's two titles. The session's name is the body.
public struct SessionNotifier: Sendable {
    private let poster: LocalNotificationPoster
    private let needsInputTitle: String
    private let turnCompletedTitle: String

    public init(
        needsInputTitle: String,
        turnCompletedTitle: String,
        poster: LocalNotificationPoster = LocalNotificationPoster()
    ) {
        self.needsInputTitle = needsInputTitle
        self.turnCompletedTitle = turnCompletedTitle
        self.poster = poster
    }

    @discardableResult
    public func requestAuthorizationIfNeeded() async -> Bool {
        await poster.requestAuthorizationIfNeeded()
    }

    public func notify(session: String, name: String, kind: SessionNotificationKind) async {
        await poster.post(
            kind, session: session,
            title: kind == .needsInput ? needsInputTitle : turnCompletedTitle,
            body: name
        )
    }
}
