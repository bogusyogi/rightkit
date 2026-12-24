import Foundation
import Observation
import UserNotifications
#if os(iOS)
import UIKit
#endif

/// Push permission, this device's token, and which peers already hold that token. The host names the
/// defaults keys, registers with the system and talks to its peers.
@MainActor @Observable
public final class PushRegistrar {
    public enum Status: Equatable, Sendable {
        case unknown, notAsked, denied, on
    }

    /// The Apple push service this build's tokens belong to.
    public nonisolated static var environment: String {
        #if DEBUG
        return "development"
        #else
        return "production"
        #endif
    }

    public private(set) var status: Status = .unknown
    public private(set) var token: String?
    public private(set) var failure: String?

    private let tokenKey: String
    private let sentKeyPrefix: String
    private let registerForRemote: @MainActor () -> Void
    private let log: @Sendable (_ event: String, _ detail: String, _ failed: Bool) -> Void
    private let describe: @Sendable (Error) -> String
    private let shortID: @Sendable (String) -> String

    /// A peer's sent token is kept under `sentKeyPrefix` followed by its id.
    public init(
        tokenKey: String, sentKeyPrefix: String,
        registerForRemote: @escaping @MainActor () -> Void,
        log: @escaping @Sendable (_ event: String, _ detail: String, _ failed: Bool) -> Void,
        describe: @escaping @Sendable (Error) -> String,
        shortID: @escaping @Sendable (String) -> String
    ) {
        self.tokenKey = tokenKey
        self.sentKeyPrefix = sentKeyPrefix
        self.registerForRemote = registerForRemote
        self.log = log
        self.describe = describe
        self.shortID = shortID
        token = UserDefaults.standard.string(forKey: tokenKey)
    }

    /// The answer comes back through `PushTokenDelegate`, so this registrar is its receiver from here on.
    private func askForToken() {
        #if os(iOS)
        PushTokenDelegate.registrar = self
        #endif
        registerForRemote()
    }

    public func refreshStatus() async {
        let settings = await UNUserNotificationCenter.current().notificationSettings()
        switch settings.authorizationStatus {
        case .notDetermined: status = .notAsked
        case .denied: status = .denied
        case .authorized, .provisional, .ephemeral: status = .on
        @unknown default: status = .unknown
        }
        if status == .on { askForToken() }
    }

    public func enable() async {
        let granted = (try? await UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound, .badge])) ?? false
        status = granted ? .on : .denied
        if granted { askForToken() }
    }

    public func didRegister(deviceToken: Data) {
        let hex = deviceToken.map { String(format: "%02x", $0) }.joined()
        failure = nil
        guard hex != token else { return }
        token = hex
        UserDefaults.standard.set(hex, forKey: tokenKey)
        log("push.token", "outcome=issued", false)
    }

    public func didFail(_ error: Error) {
        failure = error.localizedDescription
        log("push.token", "outcome=error \(describe(error))", true)
    }

    /// Gives the token to each peer that takes pushes and does not hold it yet. A peer is marked only after
    /// `register` succeeds.
    public func handOff<Target>(
        _ peers: [Target], id: (Target) -> String,
        acceptsPush: @MainActor (Target) async -> Bool,
        register: @MainActor (_ peer: Target, _ token: String) async throws -> Void
    ) async {
        guard let token else { return }
        for peer in peers where UserDefaults.standard.string(forKey: sentKeyPrefix + id(peer)) != token {
            guard await acceptsPush(peer) else { continue }
            do {
                try await register(peer, token)
                UserDefaults.standard.set(token, forKey: sentKeyPrefix + id(peer))
                log("push.register", "peer=\(shortID(id(peer))) outcome=ok", false)
            } catch {
                log("push.register", "peer=\(shortID(id(peer))) outcome=error \(describe(error))", true)
            }
        }
    }
}

#if os(iOS)
/// The app delegate that hands the system's token answers to `registrar`, which is the one that asked.
@MainActor
public final class PushTokenDelegate: NSObject, UIApplicationDelegate {
    public static var registrar: PushRegistrar?

    public func application(_ application: UIApplication,
                            didRegisterForRemoteNotificationsWithDeviceToken deviceToken: Data) {
        Self.registrar?.didRegister(deviceToken: deviceToken)
    }

    public func application(_ application: UIApplication,
                            didFailToRegisterForRemoteNotificationsWithError error: Error) {
        Self.registrar?.didFail(error)
    }
}
#endif
