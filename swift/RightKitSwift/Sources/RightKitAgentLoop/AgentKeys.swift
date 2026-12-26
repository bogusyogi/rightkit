import Foundation
import RightKitLLM

/// The provider keys of the agent. The app supplies the store with its Keychain namespace and wording.
public struct AgentKeys: Sendable {
    private let core: LLMAgentKeyStore

    public init(store: LLMAgentKeyStore) { core = store }

    public func hasKey(_ kind: AgentProviderKind) -> Bool {
        core.hasKey(provider: kind.rawValue)
    }

    public func save(_ key: String, for kind: AgentProviderKind) throws {
        do {
            try core.save(key, for: kind.rawValue)
        } catch let error as LLMAgentKeyError {
            throw AgentError.notReady(error.message)
        }
    }

    /// Throws when the key may still be stored.
    public func remove(_ kind: AgentProviderKind) throws {
        do {
            try core.remove(provider: kind.rawValue)
        } catch let error as LLMAgentKeyError {
            throw AgentError.notReady(error.message)
        }
    }

    public func read(_ kind: AgentProviderKind) -> String? {
        core.read(provider: kind.rawValue)
    }
}
