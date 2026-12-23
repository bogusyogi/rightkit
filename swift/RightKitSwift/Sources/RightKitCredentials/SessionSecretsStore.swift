// Session environment secrets with a names-only index in UserDefaults. The host names the Keychain service and index key.
import Foundation
import Security

public struct SessionSecretsStore: Sendable {
    public enum Failure: Error, LocalizedError, Equatable {
        case keychain(OSStatus)
        case invalidKey(String)

        public var errorDescription: String? {
            switch self {
            case let .keychain(status):
                return "Keychain error \(status)."
            case let .invalidKey(key):
                return "'\(key)' is not a valid session secret key."
            }
        }
    }

    private let service: String
    private let keychain: SecretsStore?
    nonisolated(unsafe) private let defaults: UserDefaults
    private let keyNamesDefaultsKey: String

    public init(
        service: String,
        keyNamesDefaultsKey: String = "session-secrets.key-names",
        defaults: UserDefaults = .standard
    ) {
        self.keyNamesDefaultsKey = keyNamesDefaultsKey
        self.service = service
        self.defaults = defaults
        keychain = try? SecretsStore(namespace: service, accessibility: .whenUnlockedThisDeviceOnly)
    }

    private func backing() throws -> SecretsStore {
        guard let keychain else { throw Failure.keychain(errSecParam) }
        return keychain
    }

    private static func map(_ error: Error) -> Error {
        guard let error = error as? SecretsError else { return error }
        switch error {
        case let .keychain(status): return Failure.keychain(status)
        case .invalid: return Failure.keychain(errSecParam)
        case .guarded: return Failure.keychain(errSecNotAvailable)
        }
    }

    public static func isValidKey(_ key: String) -> Bool {
        guard let first = key.unicodeScalars.first,
              CharacterSet.letters.contains(first) || first == "_"
        else { return false }
        return key.unicodeScalars.dropFirst().allSatisfy {
            CharacterSet.alphanumerics.contains($0) || $0 == "_"
        }
    }

    public func store(_ value: String, forKey key: String) throws {
        guard Self.isValidKey(key) else { throw Failure.invalidKey(key) }
        do {
            try backing().setString(key, value)
        } catch {
            throw Self.map(error)
        }

        var names = Set(storedKeyNames())
        names.insert(key)
        persistKeyNames(names)
    }

    public func read(forKey key: String) throws -> String? {
        do {
            return try backing().getString(key)
        } catch {
            throw Self.map(error)
        }
    }

    public func keyNames() -> [String] {
        storedKeyNames().sorted()
    }

    public func hasValue(forKey key: String) -> Bool {
        (try? backing().exists(key)) ?? false
    }

    public func environmentOverlay() throws -> [String: String] {
        var overlay: [String: String] = [:]
        for key in storedKeyNames() {
            if let value = try read(forKey: key) {
                overlay[key] = value
            }
        }
        return overlay
    }

    public func remove(forKey key: String) throws {
        do {
            try backing().delete(key)
        } catch {
            throw Self.map(error)
        }
        var names = Set(storedKeyNames())
        names.remove(key)
        persistKeyNames(names)
    }

    private func storedKeyNames() -> [String] {
        defaults.stringArray(forKey: keyNamesDefaultsKey) ?? []
    }

    private func persistKeyNames(_ names: Set<String>) {
        defaults.set(Array(names), forKey: keyNamesDefaultsKey)
    }
}
