#if !os(watchOS)
import Foundation
import RightKitAgentClient
import RightKitAppleCredentials
import Security

public enum DaemonKeychainError: Error, Equatable, Sendable {
    case status(OSStatus)
    case invalidData(account: String)
}

public protocol DaemonKeychainAccessing: Sendable {
    func read(service: String, account: String) throws -> Data?
    func write(_ data: Data, service: String, account: String, accessibility: CFString) throws
    func delete(service: String, account: String) throws
}

private struct SystemKeychain: DaemonKeychainAccessing {
    private let backend: (any AppleCredentialBackend)?

    init(backend: (any AppleCredentialBackend)? = nil) {
        self.backend = backend
    }

    private func store(_ service: String) -> AppleCredentialStore {
        AppleCredentialStore(
            service: service,
            accessGroup: nil,
            backend: backend,
            accountValidator: AppleCredentialStore.arbitraryAccounts
        )
    }

    func read(service: String, account: String) throws -> Data? {
        try unwrap(store(service).readData(account, scope: .device), account: account)
    }

    func write(_ data: Data, service: String, account: String, accessibility: CFString) throws {
        guard (accessibility as String) == (kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly as String) else {
            throw DaemonKeychainError.invalidData(account: account)
        }
        try unwrap(store(service).writeData(data, account: account, scope: .device), account: account)
    }

    func delete(service: String, account: String) throws {
        try unwrap(store(service).delete(account, scope: .device), account: account)
    }

    private func unwrap<T>(_ result: Result<T, AppleCredentialError>, account: String) throws -> T {
        switch result {
        case let .success(value): return value
        case let .failure(error):
            switch error {
            case let .keychainStatus(status): throw DaemonKeychainError.status(OSStatus(status))
            case .invalidAccount, .invalidValue: throw DaemonKeychainError.invalidData(account: account)
            case .missingEntitlement: throw DaemonKeychainError.status(-34018)
            case .unavailable: throw DaemonKeychainError.status(errSecNotAvailable)
            }
        }
    }
}

private struct StoredDaemon: Codable, Sendable {
    let base: String
    let label: String
    let targetKind: DaemonConfig.TargetKind?

    init(config: DaemonConfig) {
        base = config.base
        label = config.label
        targetKind = config.targetKind
    }
}

public struct DaemonKeychainStore: Sendable {
    private let access: any DaemonKeychainAccessing
    private let metadataService: String
    private let credentialService: String
    private let daemonsAccount = "paired-daemons"
    private let activeAccount = "active-daemon-base"

    public init(metadataService: String, credentialService: String) {
        access = SystemKeychain()
        self.metadataService = metadataService
        self.credentialService = credentialService
    }

    public init(access: any DaemonKeychainAccessing, metadataService: String, credentialService: String) {
        self.access = access
        self.metadataService = metadataService
        self.credentialService = credentialService
    }

    public func loadDaemons() throws -> [DaemonConfig] {
        guard let data = try access.read(service: metadataService, account: daemonsAccount) else {
            return []
        }
        let records = try JSONDecoder().decode([StoredDaemon].self, from: data)
        var configs: [DaemonConfig] = []
        var dropped = false
        for record in records {
            switch record.targetKind {
            case .computer:
                guard DeviceLink.peerID(fromBase: record.base) != nil else {
                    try purge(record)
                    dropped = true
                    continue
                }
                configs.append(DaemonConfig(base: record.base, token: "", label: record.label, targetKind: .computer))
            case .cloud:
                guard DaemonConfig.isValidBase(record.base),
                      let token = try loadToken(for: record.base), !token.isEmpty else {
                    dropped = true
                    continue
                }
                configs.append(DaemonConfig(base: record.base, token: token, label: record.label, targetKind: .cloud))
            case nil:
                try purge(record)
                dropped = true
            }
        }
        if dropped { try writeRecords(configs.map(StoredDaemon.init(config:))) }
        return configs
    }

    public func saveDaemons(_ daemons: [DaemonConfig]) throws {
        let previousCloud = Set(try storedRecords().filter { $0.targetKind == .cloud }.map(\.base))
        let records = daemons.map(StoredDaemon.init(config:))
        let cloudBases = Set(daemons.filter { $0.targetKind == .cloud }.map(\.base))
        do {
            for config in daemons where config.targetKind == .cloud { try saveToken(config.token, for: config.base) }
            try writeRecords(records)
            for base in previousCloud.subtracting(cloudBases) { try deleteToken(for: base) }
        } catch {
            for base in cloudBases.subtracting(previousCloud) { _ = try? deleteToken(for: base) }
            throw error
        }
    }

    public func loadActiveBase() throws -> String? {
        guard let data = try access.read(service: metadataService, account: activeAccount) else {
            return nil
        }
        return String(data: data, encoding: .utf8)
    }

    public func saveActiveBase(_ base: String?) throws {
        guard let base, !base.isEmpty else {
            try access.delete(service: metadataService, account: activeAccount)
            return
        }
        try access.write(
            Data(base.utf8),
            service: metadataService,
            account: activeAccount,
            accessibility: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        )
    }

    public func saveToken(_ token: String, for base: String) throws {
        guard !token.isEmpty, !base.isEmpty else {
            throw DaemonKeychainError.invalidData(account: credentialAccount(for: base))
        }
        try access.write(
            Data(token.utf8),
            service: credentialService,
            account: credentialAccount(for: base),
            accessibility: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        )
    }

    public func loadToken(for base: String) throws -> String? {
        guard let data = try access.read(service: credentialService, account: credentialAccount(for: base)) else {
            return nil
        }
        guard let token = String(data: data, encoding: .utf8), !token.isEmpty else {
            throw DaemonKeychainError.invalidData(account: credentialAccount(for: base))
        }
        return token
    }

    @discardableResult
    public func deleteToken(for base: String) throws -> Bool {
        try access.delete(service: credentialService, account: credentialAccount(for: base))
        return true
    }

    public func removeAll() {
        let cloud = ((try? storedRecords()) ?? []).filter { $0.targetKind == .cloud }.map(\.base)
        _ = try? access.delete(service: metadataService, account: daemonsAccount)
        _ = try? access.delete(service: metadataService, account: activeAccount)
        for base in cloud { _ = try? deleteToken(for: base) }
        Task { await DeviceLink.transport.resetPairings() }
    }

    private func writeRecords(_ records: [StoredDaemon]) throws {
        try access.write(
            try JSONEncoder().encode(records),
            service: metadataService,
            account: daemonsAccount,
            accessibility: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        )
    }

    private func purge(_ record: StoredDaemon) throws {
        if DeviceLink.peerID(fromBase: record.base) == nil, try loadToken(for: record.base) != nil {
            try deleteToken(for: record.base)
        }
    }

    private func storedRecords() throws -> [StoredDaemon] {
        guard let data = try access.read(service: metadataService, account: daemonsAccount) else {
            return []
        }
        return try JSONDecoder().decode([StoredDaemon].self, from: data)
    }

    private func credentialAccount(for base: String) -> String {
        "daemon-token:\(base)"
    }
}
#endif
