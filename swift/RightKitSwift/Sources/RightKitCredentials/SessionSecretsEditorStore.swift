import Foundation
import Observation

@MainActor
@Observable
public final class SessionSecretsEditorStore {
    public private(set) var keyNames: [String] = []

    private let secrets: SessionSecretsStore

    public init(secrets: SessionSecretsStore) {
        self.secrets = secrets
        refresh()
    }

    public func refresh() {
        keyNames = secrets.keyNames()
    }

    public func save(key: String, value: String) throws {
        try secrets.store(value, forKey: key)
        refresh()
    }

    public func remove(key: String) {
        try? secrets.remove(forKey: key)
        refresh()
    }

    public func hasValue(key: String) -> Bool {
        secrets.hasValue(forKey: key)
    }
}
