#if !os(watchOS)
// A push that wakes a phone for a paired computer: what its payload says, where a tap goes and which
// computers get the device token. The host names the keys and URL scheme and owns UIKit.
import Foundation
import UserNotifications

extension PushWakePayload {
    /// The paired computer a deep link names, if it names one.
    public func computerID(in url: URL) -> String? {
        URLComponents(url: url, resolvingAgainstBaseURL: false)?
            .queryItems?.first(where: { $0.name == computerQueryName })?.value
    }
}

public struct PushWakePayload: Sendable {
    public static let maxIdentifierLength = 128

    public let eventKey: String
    public let sessionKey: String
    public let computerKey: String
    public let computerQueryName: String
    public let urlScheme: String

    public init(eventKey: String, sessionKey: String, computerKey: String, computerQueryName: String, urlScheme: String) {
        self.eventKey = eventKey
        self.sessionKey = sessionKey
        self.computerKey = computerKey
        self.computerQueryName = computerQueryName
        self.urlScheme = urlScheme
    }

    /// What a wake notification names; nil for any other notification.
    public func target(in userInfo: [AnyHashable: Any]) -> (eventID: String?, session: String?, computer: String?)? {
        guard userInfo[eventKey] != nil else { return nil }
        return (eventID(in: userInfo), session(in: userInfo), computer(in: userInfo))
    }

    public func eventID(in userInfo: [AnyHashable: Any]) -> String? {
        guard let raw = userInfo[eventKey] as? String,
              !raw.isEmpty,
              raw.count <= Self.maxIdentifierLength,
              raw.allSatisfy({ $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-" || $0 == "_") })
        else { return nil }
        return raw
    }

    public static func identifier(_ raw: Any?) -> String? {
        guard let raw = raw as? String,
              !raw.isEmpty,
              raw.count <= maxIdentifierLength,
              raw.unicodeScalars.allSatisfy({ !$0.properties.isWhitespace && $0 != "/" && $0 != "\\" && $0.properties.generalCategory != .control })
        else { return nil }
        return raw
    }

    public func session(in userInfo: [AnyHashable: Any]) -> String? {
        Self.identifier(userInfo[sessionKey])
    }

    public func computer(in userInfo: [AnyHashable: Any]) -> String? {
        Self.identifier(userInfo[computerKey])
    }

    public static func hex(_ token: Data) -> String {
        token.map { String(format: "%02x", $0) }.joined()
    }

    public func route(session id: String?, computer: String? = nil) -> URL? {
        var components = URLComponents()
        components.scheme = urlScheme
        if let id {
            components.host = "session"
            components.path = "/" + id
            if let computer {
                components.queryItems = [URLQueryItem(name: computerQueryName, value: computer)]
            }
        } else {
            components.host = "sessions"
        }
        return components.url
    }
}

@MainActor
public final class PushWakeCoordinator {
    public static let openedMemory = 64

    public struct Host {
        public var isOn: @MainActor () -> Bool
        /// Takes over notification delivery, once, at launch.
        public var becomeDelegate: @MainActor () -> Void
        /// Asks for notification permission and registers for remote notifications.
        public var register: @MainActor () async -> Void
        public var open: @MainActor (URL) async -> Void
        public var computers: @MainActor () -> [DaemonConfig]
        public var activeBase: @MainActor () -> String?
        /// "development" or "production", as the push service expects.
        public var environment: String
        public var bundleID: @MainActor () -> String
        public var registrationFailed: @MainActor () -> Void

        public init(
            isOn: @escaping @MainActor () -> Bool,
            becomeDelegate: @escaping @MainActor () -> Void,
            register: @escaping @MainActor () async -> Void,
            open: @escaping @MainActor (URL) async -> Void,
            computers: @escaping @MainActor () -> [DaemonConfig],
            activeBase: @escaping @MainActor () -> String?,
            environment: String,
            bundleID: @escaping @MainActor () -> String,
            registrationFailed: @escaping @MainActor () -> Void
        ) {
            self.isOn = isOn
            self.becomeDelegate = becomeDelegate
            self.register = register
            self.open = open
            self.computers = computers
            self.activeBase = activeBase
            self.environment = environment
            self.bundleID = bundleID
            self.registrationFailed = registrationFailed
        }
    }

    fileprivate nonisolated let payload: PushWakePayload
    private let host: Host
    private var token: String?
    private var opened: [String] = []

    public init(payload: PushWakePayload, host: Host) {
        self.payload = payload
        self.host = host
    }

    public func start() {
        guard host.isOn() else { return }
        host.becomeDelegate()
        guard !pairedComputers().isEmpty else { return }
        Task { await host.register() }
    }

    public func computerPaired() {
        guard host.isOn() else { return }
        Task {
            if token == nil {
                await host.register()
            } else {
                await registerWithComputers()
            }
        }
    }

    public func didRegister(deviceToken: Data) {
        guard host.isOn() else { return }
        token = PushWakePayload.hex(deviceToken)
        Task { await registerWithComputers() }
    }

    /// True when wake is on and the pushed payload is a wake, so no other push handler should take it.
    public func ownsWake(_ userInfo: [AnyHashable: Any]) -> Bool {
        host.isOn() && userInfo[payload.eventKey] != nil
    }

    public func open(eventID: String?, session: String? = nil, computer: String? = nil) async {
        guard host.isOn() else { return }
        if let eventID {
            if opened.contains(eventID) { return }
            opened.append(eventID)
            if opened.count > Self.openedMemory { opened.removeFirst() }
        }
        let url: URL?
        if let session {
            url = payload.route(session: session, computer: computer)
        } else {
            url = await destination()
        }
        guard let url else { return }
        await host.open(url)
    }

    private func pairedComputers() -> [DaemonConfig] {
        host.computers().filter { $0.linkPeerID != nil }
    }

    private func registerWithComputers() async {
        guard let token else { return }
        let bundleID = host.bundleID()
        for config in pairedComputers() {
            guard let client = DaemonClientFactory.client(for: config) as? LinkSessionClient else { continue }
            do {
                try await client.registerPushToken(token, environment: host.environment, bundleID: bundleID)
            } catch {
                host.registrationFailed()
            }
        }
    }

    private func destination() async -> URL? {
        let computers = pairedComputers()
        let activeBase = host.activeBase()
        if let active = computers.first(where: { $0.base == activeBase }),
           let client = DaemonClientFactory.client(for: active) as? LinkSessionClient,
           let waiting = try? await client.sessionsNeedingYou(),
           waiting.count == 1,
           let only = waiting.first {
            return payload.route(session: only)
        }
        return payload.route(session: nil)
    }
}

/// Shows notifications as banners in the foreground and opens what a tapped wake names.
public final class PushWakeNotificationDelegate: NSObject, UNUserNotificationCenterDelegate, Sendable {
    private let coordinator: PushWakeCoordinator

    public init(coordinator: PushWakeCoordinator) {
        self.coordinator = coordinator
    }

    public func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        willPresent notification: UNNotification
    ) async -> UNNotificationPresentationOptions {
        [.banner, .sound]
    }

    public func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        didReceive response: UNNotificationResponse
    ) async {
        guard response.actionIdentifier == UNNotificationDefaultActionIdentifier,
              let target = coordinator.payload.target(in: response.notification.request.content.userInfo)
        else { return }
        await coordinator.open(eventID: target.eventID, session: target.session, computer: target.computer)
    }
}
#endif
