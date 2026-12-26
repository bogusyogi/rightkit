import Foundation
import RightKitCredentials

/// A key could not be saved. `message` is the wording the app passed in for that case.
public struct LLMAgentKeyError: Error, LocalizedError, Sendable, Equatable {
    public let message: String

    public init(message: String) { self.message = message }

    public var errorDescription: String? { message }
}

/// Provider API keys in a Keychain-backed ``SecretsStore``, one account per provider id (`api-key.<id>`).
/// A key is trimmed and must hold no inner whitespace. Keys are never logged; only outcomes are.
public struct LLMAgentKeyStore: Sendable {
    /// The user-facing wording for the three save failures, supplied by the app.
    public struct Messages: Sendable, Equatable {
        public let notAKey: String
        public let unavailable: String
        public let refused: String

        public init(notAKey: String, unavailable: String, refused: String) {
            self.notAKey = notAKey
            self.unavailable = unavailable
            self.refused = refused
        }
    }

    /// Receives (event, detail, failed) for each Keychain outcome.
    public typealias Log = @Sendable (_ event: String, _ detail: String, _ failed: Bool) -> Void

    private static let event = "keychain.agent_key"

    private let store: SecretsStore?
    private let messages: Messages
    private let log: Log
    private let describeOther: @Sendable (Error) -> String

    /// - Parameters:
    ///   - namespace: the Keychain service the keys live under.
    ///   - describeOther: how to describe an error that is not a ``SecretsError``.
    public init(namespace: String, messages: Messages, log: @escaping Log,
                describeOther: @escaping @Sendable (Error) -> String = { String(describing: $0) }) {
        self.messages = messages
        self.log = log
        self.describeOther = describeOther
        do {
            store = try SecretsStore(
                namespace: namespace,
                accessibility: .whenUnlockedThisDeviceOnly,
                guardMode: .deny
            )
        } catch {
            store = nil
            log(Self.event, "op=open outcome=error \(Self.describe(error, other: describeOther))", true)
        }
    }

    private static func describe(_ error: Error, other: @Sendable (Error) -> String) -> String {
        guard let error = error as? SecretsError else { return other(error) }
        switch error {
        case .keychain(let status): return "code=keychain status=\(status)"
        case .guarded(let variable): return "code=guarded by=\(variable)"
        case .invalid: return "code=invalid"
        }
    }

    private func name(_ provider: String) -> String { "api-key.\(provider)" }

    public func hasKey(provider: String) -> Bool {
        guard let store else { return false }
        do {
            return try store.exists(name(provider))
        } catch {
            log(Self.event, "op=exists provider=\(provider) outcome=error \(Self.describe(error, other: describeOther))", true)
            return false
        }
    }

    public func save(_ key: String, for provider: String) throws {
        let trimmed = key.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, !trimmed.contains(where: \.isWhitespace) else {
            throw LLMAgentKeyError(message: messages.notAKey)
        }
        guard let store else { throw LLMAgentKeyError(message: messages.unavailable) }
        do { try store.setString(name(provider), trimmed) } catch {
            log(Self.event, "op=save provider=\(provider) outcome=error \(Self.describe(error, other: describeOther))", true)
            throw LLMAgentKeyError(message: messages.refused)
        }
    }

    /// Throws when the key may still be stored.
    public func remove(provider: String) throws {
        guard let store else { throw LLMAgentKeyError(message: messages.unavailable) }
        do { _ = try store.delete(name(provider)) } catch {
            log(Self.event, "op=remove provider=\(provider) outcome=error \(Self.describe(error, other: describeOther))", true)
            throw error
        }
    }

    public func read(provider: String) -> String? {
        guard let store else { return nil }
        do {
            let key = try store.getString(name(provider))
            if key == nil { log(Self.event, "op=read provider=\(provider) outcome=not_found", false) }
            return key
        } catch {
            log(Self.event, "op=read provider=\(provider) outcome=error \(Self.describe(error, other: describeOther))", true)
            return nil
        }
    }
}
