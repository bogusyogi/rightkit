import Foundation

// The master password for one request, where no root key is stored: an AutoFill sheet asks for it, the key it gives lives in
// memory until that request ends, and nothing is stored.

/// A backend whose vault the typed master password can also open.
public protocol MasterPasswordBackend: CredentialBackend {
    /// Derives the key (slow, and as large in memory as the vault's header asks). A wrong password throws
    /// `.needsApp(.vaultKeyMismatch)`. The password counts as the verification of the person for this one request.
    func session(password: String) throws -> MasterPasswordSession
}

/// What one typed password opened. `end` wipes the key; the backend then answers `.needsApp(.deviceUnlockOff)`.
public struct MasterPasswordSession: Sendable {
    public let backend: any CredentialBackend
    public let end: @Sendable () -> Void

    public init(backend: any CredentialBackend, end: @escaping @Sendable () -> Void) {
        self.backend = backend
        self.end = end
    }
}

/// How much memory an extension may spend on the password: the system ends one at about 120 MB.
enum MasterPasswordLimit {
    static let maxMemoryKiB = 64 * 1024

    private struct Header: Decodable {
        struct Cost: Decodable { let memory_kib: Int }
        let kdf: Cost
    }

    /// Reads the cost the vault file asks. A header that cannot be read does not fit.
    static func fits(_ vaultURL: URL) -> Bool {
        guard let data = try? Data(contentsOf: vaultURL, options: .mappedIfSafe),
              let header = try? JSONDecoder().decode(Header.self, from: data) else { return false }
        return header.kdf.memory_kib <= maxMemoryKiB
    }

    static func keyNotStored(_ vaultURL: URL) -> ProviderError {
        .needsApp(fits(vaultURL) ? .deviceUnlockOff : .passwordNeedsApp)
    }
}

/// The typed password's key, as a store the vault-copy path reads. Never written anywhere; gone when unused too long.
final class RequestKey: RootKeyStore, @unchecked Sendable {
    static let idleSeconds: TimeInterval = 120

    let protection = RootKeyProtection.biometryCurrentSet
    private let lock = NSLock()
    private let now: @Sendable () -> Date
    private var key: Data?
    private var lastUse: Date

    init(_ key: Data, now: @escaping @Sendable () -> Date = { Date() }) {
        self.key = key.withUnsafeBytes { Data($0) }
        self.now = now
        self.lastUse = now()
    }

    deinit { wipe() }

    func store(_ key: Data) throws { throw ProviderError.failed("a typed key is never stored") }

    func read(reason: String) async throws -> Data { try take() }

    func exists() -> Bool {
        lock.lock(); defer { lock.unlock() }
        expire()
        return key != nil
    }

    func remove() throws { wipe() }

    func wipe() {
        lock.lock(); defer { lock.unlock() }
        clear()
    }

    private func take() throws -> Data {
        lock.lock(); defer { lock.unlock() }
        expire()
        guard let key else { throw ProviderError.needsApp(.deviceUnlockOff) }
        lastUse = now()
        return key.withUnsafeBytes { Data($0) }
    }

    private func expire() {
        if now().timeIntervalSince(lastUse) >= Self.idleSeconds { clear() }
    }

    private func clear() {
        if let count = key?.count { key?.resetBytes(in: 0..<count) }
        key = nil
    }
}

/// One request at a time, and the password session it may need. The session serves the requests of one open sheet (a
/// list, then one fill) until `end`, which its owner calls on completion, cancel and dismissal.
@MainActor
final class ProviderRequests {
    /// Hands the answer to the system. The key is wiped before it runs.
    typealias Completion = @MainActor () async -> Void
    /// Returns the completion of the request, or nil while the sheet goes on.
    typealias Work = @MainActor (CredentialBackend) async throws -> Completion?
    typealias Ask = @MainActor (_ wrong: Bool, _ submit: @escaping (String) -> Void, _ cancel: @escaping () -> Void) -> Void

    private let askPassword: Ask
    private let cancelled: @MainActor () -> Void
    private let failed: @MainActor (Error, IdentityRecord?) async -> Void
    private var busy = false
    private var session: MasterPasswordSession?
    private var expiry: Task<Void, Never>?
    /// The work of the request now served. Only `end` cancels it.
    private var running: Task<Void, Never>?
    /// Counts the ends. What started before one may not ask, keep a key or go on.
    private var ticket: UInt64 = 0
    /// One sheet is one of these, so this bounds the guesses a sheet takes.
    private var wrongPasswords = 0
    static let wrongPasswordLimit = 5
    var idleSeconds = RequestKey.idleSeconds

    init(askPassword: @escaping Ask,
         cancelled: @escaping @MainActor () -> Void,
         failed: @escaping @MainActor (Error, IdentityRecord?) async -> Void) {
        self.askPassword = askPassword
        self.cancelled = cancelled
        self.failed = failed
    }

    func run(_ backend: CredentialBackend, stale: IdentityRecord?, _ work: @escaping Work) {
        // A second tap: the request that runs answers. Failing this one would end it a second time.
        guard !busy else { return }
        busy = true
        // The key is in use: the unused time counts again when this request ends. It could otherwise end this one unanswered.
        expiry?.cancel()
        expiry = nil
        let started = ticket
        let verified = VerifiedBackend(session?.backend ?? backend)
        running = Task { @MainActor in
            do {
                let completion = try await work(verified)
                // Ended meanwhile: cancelled, dismissed or replaced, so there is nobody to answer.
                guard self.ticket == started else { return }
                if let completion {
                    self.drop()
                    let answering = self.ticket
                    // Still busy while the system is answered, so that no second answer starts.
                    await completion()
                    if self.ticket == answering { self.busy = false }
                } else {
                    self.busy = false
                    self.restartExpiry()
                }
            } catch ProviderError.needsApp(.deviceUnlockOff) where backend is any MasterPasswordBackend {
                guard self.ticket == started else { return }
                self.busy = false
                self.drop()
                self.ask(wrong: false, backend, stale: stale, work)
            } catch {
                guard self.ticket == started else { return }
                self.busy = false
                self.drop()
                await self.failed(error, stale)
            }
        }
    }

    /// Ends the request: what still runs for it is cancelled, so it shows no prompt, writes nothing and answers
    /// nothing, and the next one may start.
    func end() {
        running?.cancel()
        running = nil
        drop()
        busy = false
    }

    private func drop() {
        ticket &+= 1
        expiry?.cancel()
        expiry = nil
        session?.end()
        session = nil
    }

    private func ask(wrong: Bool, _ backend: CredentialBackend, stale: IdentityRecord?, _ work: @escaping Work) {
        guard wrongPasswords < Self.wrongPasswordLimit else {
            Task { await failed(ProviderError.needsApp(.tooManyWrongPasswords), stale) }
            return
        }
        let asked = ticket
        askPassword(wrong, { password in
            self.unlock(password, asked: asked, backend, stale: stale, work)
        }, {
            guard self.ticket == asked else { return }
            self.end()
            self.cancelled()
        })
    }

    private func unlock(_ password: String, asked: UInt64, _ backend: CredentialBackend, stale: IdentityRecord?,
                      _ work: @escaping Work) {
        guard !busy, ticket == asked, let backend = backend as? any MasterPasswordBackend else { return }
        busy = true
        running = Task { @MainActor in
            do {
                // The derivation is slow: off the main thread.
                let opened = try await Task.detached { try backend.session(password: password) }.value
                guard self.ticket == asked else { return opened.end() }
                self.busy = false
                self.session = opened
                self.run(backend, stale: stale, work)
            } catch ProviderError.needsApp(.vaultKeyMismatch) {
                guard self.ticket == asked else { return }
                self.busy = false
                self.wrongPasswords += 1
                guard self.wrongPasswords < Self.wrongPasswordLimit else {
                    // Not `end()`: that would cancel this task before it has answered.
                    self.drop()
                    await self.failed(ProviderError.needsApp(.tooManyWrongPasswords), stale)
                    return
                }
                self.ask(wrong: true, backend, stale: stale, work)
            } catch {
                guard self.ticket == asked else { return }
                self.busy = false
                await self.failed(error, stale)
            }
        }
    }

    private func restartExpiry() {
        expiry?.cancel()
        guard session != nil else { return }
        let wait = UInt64(idleSeconds * 1_000_000_000)
        expiry = Task { @MainActor [weak self] in
            try? await Task.sleep(nanoseconds: wait)
            guard !Task.isCancelled else { return }
            self?.end()
        }
    }
}
