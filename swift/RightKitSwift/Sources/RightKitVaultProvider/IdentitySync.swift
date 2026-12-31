import Foundation

// Identity-store sync: the vault copy (or the engine) is the source of truth, the system's ASCredentialIdentityStore is a
// cache of what AutoFill may suggest. The store holds metadata only (user names, domains, relying parties, credential ids,
// user handles); it never holds a password or a private key.
//
// The rules, in one place so they can be tested:
//
//  * Unlock, save, delete, sync pass and app launch REPLACE the whole store with the current listing. A full replace is
//    atomic and has no diff state to go stale.
//  * If the source cannot be read (locked, key invalidated), the store is left alone: stale suggestions that fail closed at
//    fill time (the vault refuses an unknown record) are better than a store emptied by a transient error.
//  * Sign-out, removal of the vault copy and an invalidated root key CLEAR the store: the account is gone from this device.
//  * Lock CLEARS the store only under `IdentityClearPolicy.onEveryLock`. The default keeps it.
//  * A failed clear is reported, never swallowed: the caller retries, and the plan treats it as unfinished.
//  * The store is not written while the person has the extension switched off (`isEnabled` false).
//  * A replace that started before a lock or a clear does not write after it. Writes reach the store one at a time, so a
//    clear also lands after a replace that was already being written.

public enum IdentitySyncTrigger: String, Equatable, Sendable {
    case appLaunch, unlocked, saved, deleted, synced, locked, signedOut, vaultRemoved, rootKeyInvalidated
}

public enum IdentityClearPolicy: Equatable, Sendable {
    /// Keep the identities when the vault locks; clear on sign-out, vault removal and an invalidated key.
    case onSignOutOnly
    /// Also clear on every lock.
    case onEveryLock
}

public enum IdentitySyncAction: Equatable, Sendable {
    case replace, clear, none
}

public enum IdentitySyncPlan {
    public static func action(for trigger: IdentitySyncTrigger, policy: IdentityClearPolicy) -> IdentitySyncAction {
        switch trigger {
        case .appLaunch, .unlocked, .saved, .deleted, .synced:
            return .replace
        case .locked:
            return policy == .onEveryLock ? .clear : .none
        case .signedOut, .vaultRemoved, .rootKeyInvalidated:
            return .clear
        }
    }
}

/// Where the current identities come from: the vault copy through its ABI, or the engine. Throws when it cannot read.
public protocol IdentitySource: Sendable {
    func identities() async throws -> [IdentityRecord]
}

/// The system identity store. The platform client implements it over `ASCredentialIdentityStore.shared`; tests use a fake.
public protocol IdentityStoreClient: Sendable {
    /// Whether the person has switched the extension on. Nothing is saved while it is off.
    func isEnabled() async -> Bool
    /// Atomically replaces every identity this provider saved.
    func replaceAll(_ records: [IdentityRecord]) async throws
    func removeAll() async throws
    /// Removes specific entries (a stale one the extension found it cannot fill).
    func remove(_ records: [IdentityRecord]) async throws
    /// Adds entries beside those already saved (an item the extension has just written).
    func save(_ records: [IdentityRecord]) async throws
}

public extension IdentityStoreClient {
    /// A store that cannot add one entry waits for the next replace.
    func save(_ records: [IdentityRecord]) async throws {}
}

public enum IdentitySyncOutcome: Equatable, Sendable {
    case replaced(count: Int)
    case unchanged
    case cleared
    /// Nothing was done, on purpose (policy, store switched off, source unreadable). The store is as it was.
    case skipped(String)
    /// A write the plan required did not happen. The caller retries.
    case failed(String)
}

/// Counts the locks and clears. Work that started under an earlier count may not write.
final class IdentityGeneration: @unchecked Sendable {
    private let lock = NSLock()
    private var value: UInt64 = 0

    var current: UInt64 {
        lock.lock(); defer { lock.unlock() }
        return value
    }

    func advance() {
        lock.lock(); defer { lock.unlock() }
        value &+= 1
    }

    /// Runs `body` only when nothing advanced since `ticket`; `advance` cannot happen while it runs.
    func ifCurrent(_ ticket: UInt64, _ body: () -> Void) {
        lock.lock(); defer { lock.unlock() }
        if value == ticket { body() }
    }
}

public actor IdentitySyncCoordinator {
    private let source: IdentitySource
    private let store: IdentityStoreClient
    private let clearPolicy: IdentityClearPolicy
    /// What was last written by this process; lets an unchanged listing skip the write. Reset by a clear.
    private var lastApplied: Set<IdentityRecord>?
    /// The tail of the chain of store writes.
    private var lastWrite: Task<Void, Never>?
    /// How many store writes were queued.
    private var writes: UInt64 = 0
    /// Reads are numbered as they start; a listing read before one already queued is out of date.
    private var reads: UInt64 = 0
    private var newestQueued: UInt64 = 0
    nonisolated let generation = IdentityGeneration()

    public init(source: IdentitySource, store: IdentityStoreClient, clearPolicy: IdentityClearPolicy = .onSignOutOnly) {
        self.source = source
        self.store = store
        self.clearPolicy = clearPolicy
    }

    public func handle(_ trigger: IdentitySyncTrigger) async -> IdentitySyncOutcome {
        await handle(trigger) {}
    }

    /// `ending` runs with the end of the earlier refreshes, so none of them can put back what it forgets.
    func handle(_ trigger: IdentitySyncTrigger, ending: @Sendable () -> Void) async -> IdentitySyncOutcome {
        switch IdentitySyncPlan.action(for: trigger, policy: clearPolicy) {
        case .none:
            // A lock that keeps the identities still ends the replaces that started before it.
            if trigger == .locked {
                generation.advance()
                ending()
            }
            return .skipped("policy keeps the identities on \(trigger.rawValue)")
        case .clear:
            return await clear(removing: ending)
        case .replace:
            return await replace(since: generation.current)
        }
    }

    /// A replace for work that started at `ticket`. `prepare` runs first and only if no lock or clear came since; it cannot
    /// overlap the removal in `clear`.
    func refresh(since ticket: UInt64, prepare: @Sendable () throws -> Void) async throws -> IdentitySyncOutcome {
        guard generation.current == ticket else { return Self.overtaken }
        try prepare()
        return await replace(since: ticket)
    }

    /// Ends every refresh that started earlier, runs `remove`, then clears the store. Nothing suspends before the clear
    /// joins the write chain, so no refresh can start in between and put back what `remove` took away.
    func clear(removing remove: @Sendable () -> Void) async -> IdentitySyncOutcome {
        generation.advance()
        remove()
        lastApplied = nil
        do {
            let store = self.store
            try await write { try await store.removeAll() }
            return .cleared
        } catch {
            // The store may still hold names the account no longer should show. Say so; do not pretend.
            return .failed("clear did not complete")
        }
    }

    private static let overtaken = IdentitySyncOutcome.skipped("overtaken by a lock or clear")

    private func replace(since ticket: UInt64) async -> IdentitySyncOutcome {
        guard await store.isEnabled() else { return .skipped("extension is switched off") }
        reads &+= 1
        let read = reads
        let records: [IdentityRecord]
        do {
            records = try await source.identities()
        } catch {
            return .skipped("source cannot be read")
        }
        // No suspension between this check and joining the write chain, so a later clear is written after this.
        guard generation.current == ticket else { return Self.overtaken }
        guard read > newestQueued else { return .skipped("overtaken by a newer listing") }
        newestQueued = read
        let set = Set(records)
        if set == lastApplied { return .unchanged }
        // Unknown until the write lands.
        lastApplied = nil
        do {
            let store = self.store
            let mine = writes &+ 1
            try await write { try await store.replaceAll(records) }
            // Only the last write queued says what the store holds.
            if mine == writes { lastApplied = set }
            return .replaced(count: records.count)
        } catch {
            lastApplied = nil
            return .failed("replace did not complete")
        }
    }

    /// Runs `operation` after every store write queued before it.
    private func write(_ operation: @escaping @Sendable () async throws -> Void) async throws {
        writes &+= 1
        let previous = lastWrite
        let task = Task {
            await previous?.value
            try await operation()
        }
        lastWrite = Task { _ = await task.result }
        try await task.value
    }

    /// Adds the identities of an item the extension has just saved, so AutoFill offers it before the app next runs.
    public func remember(_ records: [IdentityRecord]) async {
        await remember(records, since: generation.current) { true }
    }

    /// For records read while `ticket` was current. `signedIn` tells whether their account is still on this device: the
    /// app signs out in another process, whose clear this one does not see. It is asked before the write and after it, so
    /// a clear that came first is not undone, and one that came between has nothing put back behind it.
    func remember(_ records: [IdentityRecord], since ticket: UInt64,
                  while signedIn: @escaping @Sendable () -> Bool) async {
        guard await store.isEnabled(), generation.current == ticket, signedIn() else { return }
        let store = self.store
        lastApplied = nil
        try? await write {
            guard signedIn() else { return }
            do { try await store.save(records) } catch {
                if !signedIn() { try await store.remove(records) }
                throw error
            }
            if !signedIn() { try await store.remove(records) }
        }
    }

    /// Removes one identity the extension could not fill because the vault no longer holds it. A failure is not reported
    /// here: the next replace corrects the store, and a stale entry only fails closed meanwhile.
    public func forget(_ record: IdentityRecord) async {
        do {
            try await store.remove([record])
            lastApplied = nil
        } catch {
            lastApplied = nil
        }
    }
}
