#if canImport(Observation) && !os(watchOS)
import Foundation
import Observation

/// Non-secret handoff metadata passed when the strictly read-only AutoFill extension receives a
/// passkey registration request (`RegistrationOnThisPath`) and hands off creation to the host app.
public struct PasskeyRegistrationHandoff: Equatable, Sendable {
    public let rpID: String
    public let userName: String

    public init(rpID: String, userName: String) {
        self.rpID = rpID
        self.userName = userName
    }

    /// Builds a custom URL scheme handoff link (e.g. `ward://passkey/create?rp=...&user=...`) containing
    /// only non-secret relying party and username hints. Returns nil if the relying party ID is invalid.
    public func hostAppURL(scheme: String) -> URL? {
        guard !scheme.isEmpty, ServiceOrigin.normalize("https://\(rpID)") != nil else { return nil }
        var components = URLComponents()
        components.scheme = scheme
        components.host = "passkey"
        components.path = "/create"
        components.queryItems = [
            URLQueryItem(name: "rp", value: rpID),
            URLQueryItem(name: "user", value: userName),
        ]
        return components.url
    }

    /// Parses a host-app passkey creation handoff URL produced by `hostAppURL(scheme:)`.
    public static func parse(url: URL, expectedScheme: String) -> PasskeyRegistrationHandoff? {
        guard let components = URLComponents(url: url, resolvingAgainstBaseURL: false),
              components.scheme?.lowercased() == expectedScheme.lowercased(),
              components.host?.lowercased() == "passkey",
              components.path == "/create" else { return nil }
        let items = components.queryItems ?? []
        guard let rp = items.first(where: { $0.name == "rp" })?.value,
              !rp.isEmpty,
              ServiceOrigin.normalize("https://\(rp)") != nil else { return nil }
        let user = items.first(where: { $0.name == "user" })?.value ?? ""
        return PasskeyRegistrationHandoff(rpID: rp, userName: user)
    }
}

/// UI state for the AutoFill extension's own screens: finding a login, and handing over what needs the app.
public enum ReadOnlyAutoFillState: Equatable, Sendable {
    case idle
    case verifying
    case choosingLogin(candidates: [PasswordIdentityRecord])
    case needsApp(reason: NeedsAppReason, handoff: PasskeyRegistrationHandoff?)
}

/// View model shared by `WardAutoFill-iOS` and `WardAutoFill-macOS`.
///
/// This model only reads. The extension itself may write: on iOS the provider saves passwords and passkeys into the App
/// Group vault (`VaultProviderEnvironmentFactory`), and on macOS the engine does. A host without a way to write hands a
/// passkey registration to the app through this model.
@MainActor
@Observable
public final class ReadOnlyAutoFillProviderModel {
    public private(set) var state: ReadOnlyAutoFillState = .idle
    public var searchQuery: String = ""
    public let hostAppScheme: String

    public init(hostAppScheme: String = "ward") {
        self.hostAppScheme = hostAppScheme
    }

    public func beginVerifying() {
        searchQuery = ""
        state = .verifying
    }

    public func showCandidates(_ candidates: [PasswordIdentityRecord]) {
        searchQuery = ""
        state = .choosingLogin(candidates: candidates)
    }

    public func showNeedsApp(_ reason: NeedsAppReason, handoff: PasskeyRegistrationHandoff? = nil) {
        searchQuery = ""
        state = .needsApp(reason: reason, handoff: handoff)
    }

    public func showPasskeyRegistrationHandoff(rpID: String, userName: String) {
        let handoff = PasskeyRegistrationHandoff(rpID: rpID, userName: userName)
        showNeedsApp(.registrationOnThisPath, handoff: handoff)
    }

    public func reset() {
        searchQuery = ""
        state = .idle
    }

    /// Filtered candidate rows for the chooser sheet (non-secret metadata only).
    public var filteredCandidates: [PasswordIdentityRecord] {
        guard case .choosingLogin(let candidates) = state else { return [] }
        let needle = searchQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !needle.isEmpty else { return candidates }
        return candidates.filter { record in
            record.title.lowercased().contains(needle)
                || record.user.lowercased().contains(needle)
                || record.origins.contains(where: { $0.lowercased().contains(needle) })
        }
    }

    /// Non-nil when the current state is a passkey registration handoff with a valid host-app URL.
    public var handoffURL: URL? {
        guard case .needsApp(.registrationOnThisPath, let handoff) = state else { return nil }
        return handoff?.hostAppURL(scheme: hostAppScheme)
    }
}
#endif
