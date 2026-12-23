// The TinyFish web search key in the Keychain behind device authentication. The host words the prompt.
#if !os(watchOS)
import Foundation
import Observation
import RightKitCredentials

@Observable
@MainActor
public final class WebSearchCredentialStore {
    public static let tinyFishID = "tinyfish"

    public private(set) var tinyFishConfigured: Bool
    private let unlockReason: String
    private let secrets: SecretStore

    public init(unlockReason: String, secrets: SecretStore = SecretStore()) {
        self.unlockReason = unlockReason
        self.secrets = secrets
        tinyFishConfigured = secrets.isStored(kind: .toolAPIKey, id: Self.tinyFishID)
    }

    public func saveTinyFish(_ apiKey: String) throws {
        let key = apiKey.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !key.isEmpty else { return }
        try secrets.store(key, kind: .toolAPIKey, id: Self.tinyFishID)
        tinyFishConfigured = true
    }

    public func removeTinyFish() {
        try? secrets.remove(kind: .toolAPIKey, id: Self.tinyFishID)
        tinyFishConfigured = false
    }

    public func tinyFishAPIKey(gate: AppLockGate) async throws -> String? {
        guard tinyFishConfigured else { return nil }
        try await gate.unlockIfNeeded(reason: unlockReason)
        return try secrets.read(kind: .toolAPIKey, id: Self.tinyFishID)
    }
}
#endif
