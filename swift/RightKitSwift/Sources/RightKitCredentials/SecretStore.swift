// Device-credential-bound string secrets by kind and id. The host names the Keychain service.
#if !os(watchOS)
import Foundation
import LocalAuthentication
import Security

public struct SecretStore: Sendable {
    public enum Failure: Error, LocalizedError, Equatable {
        case deviceNotSecured
        case notAuthenticated
        case biometryLockedOut
        case keychain(OSStatus)

        public var errorDescription: String? {
            switch self {
            case .deviceNotSecured:
                return "Set a device passcode before storing API keys — without one, iOS cannot protect them."
            case .notAuthenticated:
                return "Authentication is required to use this credential."
            case .biometryLockedOut:
                return "Too many failed attempts. Unlock the device with your passcode, then try again."
            case let .keychain(status):
                return "Keychain error \(status)."
            }
        }
    }

    public enum Kind: String, Sendable {
        case providerAPIKey = "provider-api-key"
        case toolAPIKey = "tool-api-key"
        case forgeToken = "forge-token"
        case recoveryKey = "recovery-key"
    }

    private let service: String
    private let keychain: SecretsStore?

    public init(service: String) {
        self.service = service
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

    public struct Availability: Sendable, Equatable {
        public let canEvaluate: Bool
        public let biometryKind: LABiometryType
        public let reason: String?
    }

    public static func availability() -> Availability {
        let context = LAContext()
        var error: NSError?
        let ok = context.canEvaluatePolicy(.deviceOwnerAuthentication, error: &error)
        return Availability(
            canEvaluate: ok,
            biometryKind: context.biometryType,
            reason: ok ? nil : (error?.localizedDescription ?? "Authentication is unavailable.")
        )
    }

    public func store(_ secret: String, kind: Kind, id: String) throws {
        do {
            try backing().setString(account(kind: kind, id: id), secret)
        } catch {
            throw Self.map(error)
        }
    }

    public func read(kind: Kind, id: String) throws -> String? {
        do {
            return try backing().getString(account(kind: kind, id: id))
        } catch {
            throw Self.map(error)
        }
    }

    public func remove(kind: Kind, id: String) throws {
        do {
            try backing().delete(account(kind: kind, id: id))
        } catch {
            throw Self.map(error)
        }
    }

    public func isStored(kind: Kind, id: String) -> Bool {
        (try? backing().exists(account(kind: kind, id: id))) ?? false
    }

    private func account(kind: Kind, id: String) -> String {
        "\(kind.rawValue):\(id)"
    }
}
#endif
