#if os(macOS)
import CryptoKit
import Foundation
import OSLog
import RightKitAppleCredentials

public struct ClipSealConfiguration: Sendable {
    public let magic: Data
    public let service: String
    public let account: String
    public let logSubsystem: String
    public let logCategory: String

    public init(magic: Data, service: String, account: String, logSubsystem: String, logCategory: String) {
        self.magic = magic
        self.service = service
        self.account = account
        self.logSubsystem = logSubsystem
        self.logCategory = logCategory
    }
}

public final class ClipSeal: @unchecked Sendable {
    public let magic: Data
    private let account: String
    private let store: AppleCredentialStore
    private let log: Logger

    public init(_ configuration: ClipSealConfiguration, store: AppleCredentialStore? = nil) {
        magic = configuration.magic
        account = configuration.account
        self.store = store ?? AppleCredentialStore(service: configuration.service)
        log = Logger(subsystem: configuration.logSubsystem, category: configuration.logCategory)
    }

    public enum Prepared: Equatable {
        case ready
        case fresh
        case unavailable
    }

    private let lock = NSLock()
    private var key: SymmetricKey?
    private var switchOn = true
    /// `prepare` found nothing sealed and sealing off, so it loaded no key.
    private var keyPending = false
    private let pendingLoad = NSLock()

    public var enabled: Bool {
        lock.lock(); defer { lock.unlock() }
        return switchOn
    }

    public func setEnabled(_ on: Bool) {
        lock.lock(); defer { lock.unlock() }
        switchOn = on
    }

    private func currentKey() -> SymmetricKey? {
        lock.lock(); defer { lock.unlock() }
        return key
    }

    private func setKey(_ value: SymmetricKey) {
        lock.lock(); defer { lock.unlock() }
        key = value
    }

    /// The key to seal with. When sealing was off at `prepare` it is loaded, or created, by the first write
    /// after it is turned on: without it every write of the session would fail.
    private func sealingKey() -> SymmetricKey? {
        if let key = currentKey() { return key }
        pendingLoad.lock(); defer { pendingLoad.unlock() }
        if let key = currentKey() { return key }
        lock.lock()
        let pending = keyPending
        lock.unlock()
        guard pending else { return nil }
        guard case .ready(let loaded) = loadKey(create: true) else {
            log.error("clipboard history key not readable; the copy is not kept")
            return nil
        }
        setKey(loaded)
        return loaded
    }

    public func isSealed(_ data: Data) -> Bool {
        data.starts(with: magic)
    }

    private enum KeyLoad {
        case ready(SymmetricKey)
        case missing
        case unreadable
    }

    private func loadKey(create: Bool) -> KeyLoad {
        switch store.read(account, scope: .device) {
        case .success(let text?):
            guard let key = decode(text) else { return .unreadable }
            return .ready(key)
        case .success(nil):
            guard create else { return .missing }
            let fresh = SymmetricKey(size: .bits256).withUnsafeBytes { Data($0) }
            guard case .success = store.write(fresh.base64EncodedString(), account: account, scope: .device) else {
                return .unreadable
            }
            guard case .success(let text?) = store.read(account, scope: .device),
                  let key = decode(text) else { return .unreadable }
            return .ready(key)
        case .failure:
            return .unreadable
        }
    }

    private func decode(_ text: String) -> SymmetricKey? {
        guard let raw = Data(base64Encoded: text), raw.count == 32 else { return nil }
        return SymmetricKey(data: raw)
    }

    private func hasHeader(_ url: URL) -> Bool {
        guard let handle = try? FileHandle(forReadingFrom: url) else { return false }
        defer { try? handle.close() }
        return (try? handle.read(upToCount: magic.count)) == magic
    }

    private func historyFiles(_ dir: URL) -> [URL] {
        var urls = [ClipDisk.indexURL(dir), ClipDisk.boardsURL(dir), ClipDisk.coloursURL(dir)]
        for folder in [ClipDisk.itemsDir(dir), ClipDisk.thumbsDir(dir)] {
            let names = (try? FileManager.default.contentsOfDirectory(atPath: folder.path)) ?? []
            urls += names.filter { !$0.hasPrefix(".") }.map { folder.appendingPathComponent($0) }
        }
        return urls
    }

    private func anySealed(_ dir: URL) -> Bool {
        historyFiles(dir).contains { hasHeader($0) }
    }

    private func clear(_ dir: URL) {
        let manager = FileManager.default
        try? manager.removeItem(at: ClipDisk.indexURL(dir))
        try? manager.removeItem(at: ClipDisk.boardsURL(dir))
        for folder in [ClipDisk.itemsDir(dir), ClipDisk.thumbsDir(dir)] {
            for name in (try? manager.contentsOfDirectory(atPath: folder.path)) ?? [] {
                try? manager.removeItem(at: folder.appendingPathComponent(name))
            }
        }
    }

    private func migrate(_ dir: URL) {
        for url in historyFiles(dir) {
            guard let bytes = try? Data(contentsOf: url), !isSealed(bytes), let sealed = seal(bytes) else {
                continue
            }
            try? atomicWrite(sealed, to: url)
        }
    }

    public func atomicWrite(_ data: Data, to url: URL) throws {
        try data.write(to: url, options: .atomic)
        chmod(url.path, 0o600)
    }

    public func prepare(dir: URL, owner: Bool) -> Prepared {
        let sealedPresent = anySealed(dir)
        if !sealedPresent && !enabled {
            lock.lock()
            keyPending = owner
            lock.unlock()
            return .ready
        }
        if !owner {
            if case .ready(let loaded) = loadKey(create: false) {
                setKey(loaded)
                return .ready
            }
            return .unavailable
        }
        switch loadKey(create: !sealedPresent) {
        case .ready(let loaded):
            setKey(loaded)
            if enabled { migrate(dir) }
            return .ready
        case .missing, .unreadable:
            log.error("clipboard history key not readable; history left on disk and not used this session")
            return .unavailable
        }
    }

    public func seal(_ plain: Data) -> Data? {
        guard let key = sealingKey(),
              let box = try? AES.GCM.seal(plain, using: key, authenticating: magic),
              let combined = box.combined else { return nil }
        return magic + combined
    }

    public func open(_ sealed: Data) -> Data? {
        guard sealed.starts(with: magic), let key = currentKey() else { return nil }
        guard let box = try? AES.GCM.SealedBox(combined: sealed.dropFirst(magic.count)) else { return nil }
        return try? AES.GCM.open(box, using: key, authenticating: magic)
    }

    public func read(_ url: URL) -> Data? {
        guard let bytes = try? Data(contentsOf: url) else { return nil }
        return isSealed(bytes) ? open(bytes) : bytes
    }

    public func write(_ plain: Data, to url: URL) throws {
        if enabled {
            guard let sealed = seal(plain) else { throw CocoaError(.fileWriteUnknown) }
            try atomicWrite(sealed, to: url)
        } else {
            try atomicWrite(plain, to: url)
        }
    }
}
#endif
