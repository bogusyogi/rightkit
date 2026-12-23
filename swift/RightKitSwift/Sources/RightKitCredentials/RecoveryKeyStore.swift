#if !os(watchOS)
import Foundation

public struct RecoveryBackup: Equatable, Sendable {
    public let displayText: String
    public let createdAt: Date

    public init(displayText: String, createdAt: Date = Date()) {
        self.displayText = displayText
        self.createdAt = createdAt
    }
}

/// The host supplies the user-facing wording.
public enum RecoveryKeyError: Error, Equatable, Sendable {
    case noSecretToBackUp
    case invalidRestoreInput
}

/// A generated account recovery key held in a ``SecretStore``. A key found under `legacyKind` is moved to `kind`.
public struct RecoveryKeyStore: Sendable {
    private let secretStore: SecretStore
    private let kind: SecretStore.Kind
    private let legacyKind: SecretStore.Kind?
    private let accountId: String

    public init(secretStore: SecretStore, kind: SecretStore.Kind, legacyKind: SecretStore.Kind?, accountId: String) {
        self.secretStore = secretStore
        self.kind = kind
        self.legacyKind = legacyKind
        self.accountId = accountId
    }

    public func makeBackup() throws -> RecoveryBackup {
        if let existing = try storedKey() {
            return RecoveryBackup(displayText: existing)
        }
        let generated = Self.generateRecoveryKey()
        try secretStore.store(generated, kind: kind, id: accountId)
        return RecoveryBackup(displayText: generated)
    }

    /// The key inside a scanned recovery link's `key` query item, or the whole text when there is none.
    public static func recoveryText(fromScanned url: URL) -> String {
        URLComponents(url: url, resolvingAgainstBaseURL: false)?
            .queryItems?.first(where: { $0.name == "key" })?.value ?? url.absoluteString
    }

    public func restore(from input: String) throws {
        let trimmed = input.trimmingCharacters(in: .whitespacesAndNewlines)
        guard Self.isValidRecoveryKey(trimmed) else { throw RecoveryKeyError.invalidRestoreInput }
        try secretStore.store(trimmed, kind: kind, id: accountId)
        if let legacyKind, secretStore.isStored(kind: legacyKind, id: accountId) {
            try secretStore.remove(kind: legacyKind, id: accountId)
        }
    }

    public func hasBackup() -> Bool {
        if secretStore.isStored(kind: kind, id: accountId) { return true }
        guard let legacyKind else { return false }
        return secretStore.isStored(kind: legacyKind, id: accountId)
    }

    private func storedKey() throws -> String? {
        if let current = try secretStore.read(kind: kind, id: accountId) {
            return current
        }
        guard let legacyKind, let borrowed = try secretStore.read(kind: legacyKind, id: accountId) else {
            return nil
        }
        try secretStore.store(borrowed, kind: kind, id: accountId)
        try secretStore.remove(kind: legacyKind, id: accountId)
        return borrowed
    }

    public static func generateRecoveryKey() -> String {
        let alphabet = Array("ABCDEFGHJKLMNPQRSTUVWXYZ23456789")
        var chars: [Character] = []
        for _ in 0..<20 {
            chars.append(alphabet.randomElement()!)
        }
        return stride(from: 0, to: chars.count, by: 4)
            .map { String(chars[$0..<min($0 + 4, chars.count)]) }
            .joined(separator: "-")
    }

    public static func isValidRecoveryKey(_ input: String) -> Bool {
        let stripped = input.replacingOccurrences(of: "-", with: "").uppercased()
        guard stripped.count >= 8 else { return false }
        let allowed = Set("ABCDEFGHJKLMNPQRSTUVWXYZ23456789")
        return stripped.allSatisfy { allowed.contains($0) }
    }
}
#endif
