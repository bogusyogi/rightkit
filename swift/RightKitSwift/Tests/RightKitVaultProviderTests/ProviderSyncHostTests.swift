#if canImport(AuthenticationServices) && !os(watchOS)
import Foundation
import XCTest
@testable import RightKitVaultProvider

// The host and the coordinator under sign-out and lock, with fakes. No Keychain, App Group or system identity store.

private final class HostKeys: RootKeyStore, @unchecked Sendable {
    let protection = RootKeyProtection.biometryCurrentSet
    var removeFails = false

    func store(_ key: Data) throws {}
    func read(reason: String) async throws -> Data { throw ProviderError.verificationFailed }
    func exists() -> Bool { false }
    func remove() throws {
        if removeFails { throw ProviderError.failed("the root key could not be removed") }
    }
}

/// Holds its caller until `open`; `reached` returns once a caller is held.
private actor Gate {
    private var held: CheckedContinuation<Void, Never>?
    private var watcher: CheckedContinuation<Void, Never>?

    func pass() async {
        await withCheckedContinuation { continuation in
            held = continuation
            watcher?.resume()
            watcher = nil
        }
    }

    func reached() async {
        if held != nil { return }
        await withCheckedContinuation { watcher = $0 }
    }

    func open() {
        held?.resume()
        held = nil
    }
}

private actor EventStore: IdentityStoreClient {
    private(set) var events: [String] = []
    private let replaceGate: Gate?

    init(replaceGate: Gate? = nil) { self.replaceGate = replaceGate }

    func isEnabled() async -> Bool { true }
    func replaceAll(_ records: [IdentityRecord]) async throws {
        await replaceGate?.pass()
        events.append("replace")
    }
    func removeAll() async throws { events.append("clear") }
    func remove(_ records: [IdentityRecord]) async throws {}
}

private struct GatedSource: IdentitySource {
    var gate: Gate?

    func identities() async throws -> [IdentityRecord] {
        await gate?.pass()
        return [.password(recordID: "item_1", service: ServiceIdentifierValue(kind: .domain, identifier: "example.com"),
                          user: "alice")]
    }
}

/// Only the first read waits at the gate, and it answers an empty listing.
private actor FirstReadHeld: IdentitySource {
    private let gate: Gate
    private var first = true

    init(gate: Gate) { self.gate = gate }

    func identities() async throws -> [IdentityRecord] {
        guard first else { return try await GatedSource().identities() }
        first = false
        await gate.pass()
        return []
    }
}

private final class KeyReader: @unchecked Sendable {
    var read: (@Sendable () async throws -> Data)?
}

final class ProviderSyncHostTests: XCTestCase {
    private let key = Data(repeating: 2, count: 32)

    private func temporaryVaultURL() throws -> URL {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: directory) }
        return directory.appendingPathComponent("vault-copy.bin", isDirectory: false)
    }

    private func makeHost(_ url: URL, keys: HostKeys = HostKeys(), store: EventStore, gate: Gate? = nil,
                      reader: KeyReader = KeyReader()) -> ProviderSyncHost {
        ProviderSyncHost(vaultURL: url, rootKeys: keys, store: store) { _, rootKey in
            reader.read = rootKey
            return GatedSource(gate: gate)
        }
    }

    private func assertNoSessionKey(_ reader: KeyReader) async throws {
        let read = try XCTUnwrap(reader.read)
        do {
            _ = try await read()
            XCTFail("the key must be forgotten")
        } catch {
            XCTAssertEqual(error as? ProviderError, .needsApp(.notEnrolled))
        }
    }

    func testSignOutThrowsButStillClearsOnceWhenTheKeyCannotBeRemoved() async throws {
        let url = try temporaryVaultURL()
        let keys = HostKeys()
        let store = EventStore()
        let host = makeHost(url, keys: keys, store: store)
        _ = try await host.vaultUnlocked(sealedVault: Data([1]), rootKey: key)
        keys.removeFails = true
        do {
            _ = try await host.signedOut()
            XCTFail("the removal failure must be thrown")
        } catch {
            XCTAssertEqual(error as? ProviderError, .failed("the root key could not be removed"))
        }
        let events = await store.events
        XCTAssertEqual(events, ["replace", "clear"])
        XCTAssertFalse(FileManager.default.fileExists(atPath: url.path))
    }

    func testTheKeyIsGoneAfterALock() async throws {
        let reader = KeyReader()
        let host = makeHost(try temporaryVaultURL(), store: EventStore(), reader: reader)
        _ = try await host.vaultUnlocked(sealedVault: Data([1]), rootKey: key)
        let held = try await XCTUnwrap(reader.read)()
        XCTAssertEqual(held, key)
        _ = await host.vaultLocked()
        try await assertNoSessionKey(reader)
    }

    func testARefreshOvertakenBySignOutWritesNothing() async throws {
        let url = try temporaryVaultURL()
        let gate = Gate()
        let store = EventStore()
        let reader = KeyReader()
        let host = makeHost(url, store: store, gate: gate, reader: reader)
        let key = self.key
        let late = Task { try await host.vaultUnlocked(sealedVault: Data([1]), rootKey: key) }
        await gate.reached()
        _ = try await host.signedOut()
        await gate.open()
        let outcome = try await late.value
        XCTAssertEqual(outcome, .skipped("overtaken by a lock or clear"))
        let events = await store.events
        XCTAssertEqual(events, ["clear"])
        XCTAssertFalse(FileManager.default.fileExists(atPath: url.path))
        try await assertNoSessionKey(reader)
    }

    func testARefreshOvertakenByALockThatKeepsTheIdentitiesWritesNoIdentity() async throws {
        let gate = Gate()
        let store = EventStore()
        let host = makeHost(try temporaryVaultURL(), store: store, gate: gate)
        let key = self.key
        let late = Task { try await host.itemSaved(sealedVault: Data([1]), rootKey: key) }
        await gate.reached()
        _ = await host.vaultLocked()
        await gate.open()
        let outcome = try await late.value
        XCTAssertEqual(outcome, .skipped("overtaken by a lock or clear"))
        let events = await store.events
        XCTAssertEqual(events, [])
    }

    func testARefreshOvertakenByAnInvalidatedKeyWritesNoIdentity() async throws {
        let gate = Gate()
        let store = EventStore()
        let reader = KeyReader()
        let host = makeHost(try temporaryVaultURL(), store: store, gate: gate, reader: reader)
        let key = self.key
        let late = Task { try await host.vaultSynced(sealedVault: Data([1]), rootKey: key) }
        await gate.reached()
        _ = await host.rootKeyInvalidated()
        await gate.open()
        let outcome = try await late.value
        XCTAssertEqual(outcome, .skipped("overtaken by a lock or clear"))
        let events = await store.events
        XCTAssertEqual(events, ["clear"])
        try await assertNoSessionKey(reader)
    }

    func testALockForgetsTheKeyWithTheEndOfEarlierRefreshes() async throws {
        let sync = IdentitySyncCoordinator(source: GatedSource(), store: EventStore())
        let generation = sync.generation
        let ticket = generation.current
        nonisolated(unsafe) var ended = 0
        _ = await sync.handle(.locked) {
            XCTAssertNotEqual(generation.current, ticket)
            ended += 1
        }
        _ = await sync.handle(.rootKeyInvalidated) { ended += 1 }
        XCTAssertEqual(ended, 2)
    }

    func testAnOlderListingIsNotWrittenAfterANewerOne() async throws {
        let gate = Gate()
        let store = EventStore()
        let source = FirstReadHeld(gate: gate)
        let sync = IdentitySyncCoordinator(source: source, store: store)
        let older = Task { await sync.handle(.unlocked) }
        await gate.reached()
        let newer = await sync.handle(.saved)
        XCTAssertEqual(newer, .replaced(count: 1))
        await gate.open()
        let outcome = await older.value
        XCTAssertEqual(outcome, .skipped("overtaken by a newer listing"))
        let events = await store.events
        XCTAssertEqual(events, ["replace"])
    }

    func testAnOldTicketDoesNotPrepare() async throws {
        let store = EventStore()
        let sync = IdentitySyncCoordinator(source: GatedSource(), store: store)
        let ticket = sync.generation.current
        _ = await sync.clear {}
        let outcome = try await sync.refresh(since: ticket) { XCTFail("an old ticket must not install the copy") }
        XCTAssertEqual(outcome, .skipped("overtaken by a lock or clear"))
    }

    func testTheRemovalEndsTheRefreshesBeforeIt() async {
        let sync = IdentitySyncCoordinator(source: GatedSource(), store: EventStore())
        let ticket = sync.generation.current
        let generation = sync.generation
        let outcome = await sync.clear { XCTAssertNotEqual(generation.current, ticket) }
        XCTAssertEqual(outcome, .cleared)
    }

    func testAClearLandsAfterAReplaceAlreadyBeingWritten() async {
        let gate = Gate()
        let store = EventStore(replaceGate: gate)
        let sync = IdentitySyncCoordinator(source: GatedSource(), store: store)
        let replacing = Task { await sync.handle(.unlocked) }
        await gate.reached()
        let before = sync.generation.current
        let clearing = Task { await sync.handle(.signedOut) }
        while sync.generation.current == before { await Task.yield() }
        await gate.open()
        _ = await replacing.value
        let cleared = await clearing.value
        XCTAssertEqual(cleared, .cleared)
        let events = await store.events
        XCTAssertEqual(events, ["replace", "clear"])
    }
}
#endif
