#if os(macOS)
import Foundation
import RightKitAgentSessions
import RightKitAppleCredentials
import RightKitCredentials
import Security

/// Reads a keychain item another app owns, one lookup at a time.
public enum ForeignKeychainItem {
    public static func newest(services: [String]) -> ForeignGenericPassword.Located? {
        RightKitKeychainGate.serialized {
            ForeignGenericPassword.newest(services: services)
        }
    }

    public static func modifiedAt(services: [String]) -> Date? {
        newest(services: services)?.modifiedAt
    }

    /// Without `interactive` macOS shows no prompt; a refusal is then retried through the security tool when
    /// the user agreed to it.
    static func read(service: String, persistentRef: Data, interactive: Bool, rescueAgreed: () -> Bool,
                     log: UsageLog) -> Result<Data, ForeignGenericPassword.ReadFailure> {
        let policy: ForeignGenericPassword.Policy = interactive ? .allowPrompt : .noPrompt
        let outcome = RightKitKeychainGate.serialized {
            ForeignGenericPassword.readDetailed(persistentRef: persistentRef, policy: policy)
        }.map(\.data)

        if !interactive, case .failure(let failure) = outcome, wasRefused(failure), rescueAgreed(),
           let rescued = ForeignGenericPassword.readWithSecurityTool(service: service,
                                                                  account: NSUserName()) {
            log.write(.default, "\(service) read via the security tool after a refusal")
            log.record("keychain.rescued_via_security_tool", [:])
            return .success(rescued)
        }
        return outcome
    }

    static func status(for error: ForeignGenericPassword.ReadError) -> OSStatus {
        switch error {
        case .notFound:            return errSecItemNotFound
        case .interactionRequired: return errSecInteractionNotAllowed
        case .accessDenied:        return errSecAuthFailed
        case .invalidArguments:    return errSecParam
        case .keychainStatus(let raw): return raw
        }
    }

    static func wasRefused(_ failure: ForeignGenericPassword.ReadFailure) -> Bool {
        failure.error == .interactionRequired || failure.error == .accessDenied
    }

    static func wasTransient(_ failure: ForeignGenericPassword.ReadFailure) -> Bool {
        failure.status == -25320
            || failure.status == -60008
    }
}

/// The sign-in Claude Code keeps in the keychain.
struct ClaudeCodeCredential: Sendable {
    let accessToken: String
    let expiresAt: Date
    let subscriptionType: String?

    var isExpired: Bool { expiresAt <= Date() }

    static func read(services: [String], interactive: Bool, rescueAgreed: () -> Bool,
                     log: UsageLog) throws -> ClaudeCodeCredential {
        guard let winner = ForeignKeychainItem.newest(services: services) else {
            log.write(.error, "keychain read failed: no item under \(services.joined(separator: ", "))")
            log.record("keychain.no_item", ["services": services.count])
            throw UsageSourceError.needsAuth
        }

        let outcome = ForeignKeychainItem.read(
            service: winner.service,
            persistentRef: winner.persistentRef,
            interactive: interactive,
            rescueAgreed: rescueAgreed,
            log: log
        )

        switch outcome {
        case .success(let data):
            return try decode(data, services: services, log: log)
        case .failure(let failure):
            // One status per kind of failure: a skipped read's raw status is errSecItemNotFound, although
            // the item exists.
            let status = ForeignKeychainItem.status(for: failure.error)
            log.write(.error, "keychain read of \(services.joined(separator: ", ")) failed: OSStatus \(status) (\(Self.explain(status)))")
            log.record("keychain.read_failed", ["osstatus": Int(status)])
            if ForeignKeychainItem.wasTransient(failure) { throw UsageSourceError.credentialExpired }
            throw ForeignKeychainItem.wasRefused(failure)
                ? UsageSourceError.accessDenied
                : UsageSourceError.needsAuth
        }
    }

    private static func decode(_ data: Data, services: [String], log: UsageLog) throws -> ClaudeCodeCredential {
        struct Payload: Decodable {
            struct OAuth: Decodable {
                let accessToken: String
                let expiresAt: Double
                let subscriptionType: String?
            }
            let claudeAiOauth: OAuth
        }

        let decoder = JSONDecoder()
        guard let payload = try? decoder.decode(Payload.self, from: data) else {
            throw UsageSourceError.needsAuth
        }

        guard !payload.claudeAiOauth.accessToken.isEmpty else {
            log.write(.error, "\(services.joined(separator: ", ")) holds an emptied credential — needs a fresh sign-in")
            log.record("keychain.credential_emptied", [:])
            throw UsageSourceError.signedOutByOwner
        }

        return ClaudeCodeCredential(
            accessToken: payload.claudeAiOauth.accessToken,
            expiresAt: Date(timeIntervalSince1970: payload.claudeAiOauth.expiresAt / 1000),
            subscriptionType: payload.claudeAiOauth.subscriptionType
        )
    }

    private static func explain(_ status: OSStatus) -> String {
        switch status {
        case errSecItemNotFound:          return "no such item — Claude Code has not signed in"
        case errSecInteractionNotAllowed: return "access not permitted without interaction"
        case errSecUserCanceled:          return "the access prompt was dismissed or denied"
        case errSecAuthFailed:            return "authorisation failed"
        default:
            return (SecCopyErrorMessageString(status, nil) as String?) ?? "unknown"
        }
    }
}

typealias ClaudeCodeKeychain = RightKitPromptedCredential<ClaudeCodeCredential>

extension RightKitPromptedCredential where Credential == ClaudeCodeCredential {
    convenience init(services: [String], refusals: UserDefaults, rescueAgreed: @escaping @Sendable () -> Bool,
                     log: UsageLog) {
        self.init(
            refusalKey: services.first ?? "claude", refusals: refusals,
            accessDenied: UsageSourceError.accessDenied,
            isAccessDenied: { if case UsageSourceError.accessDenied = $0 { return true }; return false },
            isExpired: { $0.isExpired },
            modifiedAt: { ForeignKeychainItem.modifiedAt(services: services) },
            reader: {
                try ClaudeCodeCredential.read(services: services, interactive: $0, rescueAgreed: rescueAgreed, log: log)
            })
    }
}
#endif
