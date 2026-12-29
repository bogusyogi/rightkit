// The `CloudSyncRunning` the package coordinator drives. One pass = (1) turn library deletions into
// engine tombstones, (2) the engine's pull -> tombstones -> upload -> apply -> commit-token pass,
// (3) Mac-completion reconciliation, (4) device announce. Also owns the Mac hand-off writes
// (QueueRequest submit/cancel) through the same transport.

import Foundation
import RightKitCloudSync

enum SyncPassReport: Sendable {
    case started
    case finished(SyncResult)
}

actor IngestSyncRunner: CloudSyncRunning {
    typealias Engine = CloudSyncEngine<IngestSyncAdapter>

    private let transport: any SyncTransport
    private let bridge: IngestSyncBridge
    private let directory: URL
    private let stateFileName: String
    private let enabledStore: any SyncEnabledStoring
    private let messages: SyncMessages
    private let events: any SyncEventSink
    private let deviceName: String
    private let report: @Sendable (SyncPassReport) -> Void
    private let catchUp: @Sendable () -> Void

    private var engine: Engine?

    init(
        transport: any SyncTransport,
        bridge: IngestSyncBridge,
        directory: URL,
        stateFileName: String,
        enabledStore: any SyncEnabledStoring,
        deviceName: String,
        messages: SyncMessages,
        events: any SyncEventSink = NullSyncEventSink(),
        report: @escaping @Sendable (SyncPassReport) -> Void,
        catchUp: @escaping @Sendable () -> Void
    ) {
        self.transport = transport
        self.bridge = bridge
        self.directory = directory
        self.stateFileName = stateFileName
        self.enabledStore = enabledStore
        self.deviceName = deviceName
        self.messages = messages
        self.events = events
        self.report = report
        self.catchUp = catchUp
    }

    var snapshot: CloudSyncState? { get async { await engine?.snapshot } }
    var failureMessages: SyncMessages { messages }

    // MARK: CloudSyncRunning

    func setEnabled(_ enabled: Bool) async {
        if let engine { await engine.setEnabled(enabled) } else { enabledStore.setEnabled(enabled) }
    }

    func accountDidChange() async {
        await engine?.accountDidChange()
    }

    func retryDelayRemaining() async -> TimeInterval? { await engine?.retryDelayRemaining() }

    func sync() async -> SyncResult {
        guard enabledStore.isEnabled else { return .disabled }
        report(.started)
        let result = await runPass()
        if enabledStore.isEnabled { report(.finished(result)) }
        return result
    }

    private func runPass() async -> SyncResult {
        guard await bridge.isLibraryLoaded else { return libraryNotLoaded() }
        let engine: Engine
        do { engine = try await ensureEngine() } catch {
            events.record("sync_bootstrap_failed", fields: ["error": String(error.localizedDescription.prefix(200))])
            return SyncResult(status: .unavailable(messages.failure(for: error)))
        }

        // A state file that cannot be read would look like nothing was ever published.
        do { try await engine.reloadStateIfNeeded() } catch {
            events.record("sync_state_load_failed", fields: ["error": String(error.localizedDescription.prefix(200))])
            return SyncResult(status: .unavailable(messages.failure(for: error)))
        }

        // 1. A recorded delete becomes a tombstone before the engine pulls, so a remote copy
        //    can never resurrect it. The account is bound first: another account's published
        //    ids must not decide what is deleted or lost in this one.
        do {
            if try await engine.bindAccountIfReady() {
                let state = await engine.snapshot
                guard let deletions = await bridge.localDeletions(state: state) else { return libraryNotLoaded() }
                for item in deletions.toTombstone {
                    do {
                        try await engine.markDeleted(item.id)
                        await bridge.finishDeletions([item])
                    } catch {
                        events.record("sync_mark_deleted_failed", fields: ["error": String(error.localizedDescription.prefix(200))])
                    }
                }
                await bridge.finishDeletions(deletions.stored)
                if deletions.hasNewLoss {
                    // The token goes first: a mapping is only dropped once its record will be fetched again.
                    events.record("sync_library_lost", fields: ["count": String(deletions.lost.count)])
                    try await engine.resetChangeToken()
                }
                await bridge.noteLost(deletions.lost)
            }
        } catch is CancellationError {
            return .disabled
        } catch {
            return SyncResult(status: .unavailable(messages.failure(for: error)))
        }

        // 2. Engine pass.
        guard await bridge.isLibraryLoaded else { return libraryNotLoaded() }
        var result = await engine.sync()
        guard enabledStore.isEnabled else { return .disabled }
        guard await bridge.isLibraryLoaded else { return libraryNotLoaded() }

        // 3. A request that finished on the Mac and whose transcript is now local.
        let after = await engine.snapshot
        await bridge.reconcileMacCompletions(tombstones: Set(after.tombstones.keys))

        // 4. Device announce (the Mac tells "no iPhone" from "iPhone asleep").
        let announceable: Bool
        switch result.status {
        case .ready: announceable = true
        case .unavailable(let message): announceable = message == messages.pendingChanges
        case .disabled: announceable = false
        }
        if announceable {
            do {
                try await write(device: DevicePayload(id: await bridge.currentDeviceID(), name: deviceName, platform: .iphone), via: engine)
            } catch is CancellationError {
                return .disabled
            } catch {
                if case .ready = result.status { result.status = .unavailable(messages.failure(for: error)) }
            }
        }
        if case .ready = result.status { await bridge.markSynced() }
        return result
    }

    private func libraryNotLoaded() -> SyncResult {
        events.record("sync_library_not_loaded", fields: [:])
        return SyncResult(status: .unavailable(messages.libraryUnavailable))
    }

    // MARK: Engine bootstrap

    private func ensureEngine() async throws -> Engine {
        if let engine { return engine }
        let engine = Engine(
            adapter: IngestSyncAdapter(bridge: bridge),
            transport: transport,
            stateStore: FileSyncStateStore(fileURL: directory.appendingPathComponent(stateFileName)),
            enabledStore: enabledStore,
            events: events,
            configuration: configuration
        )
        let catchUp = self.catchUp
        await engine.onSubscriptionReady { catchUp() }
        self.engine = engine
        return engine
    }

    private var configuration: CloudSyncConfiguration {
        var config = CloudSyncConfiguration()
        config.messages = messages
        return config
    }

    // MARK: Mac hand-off

    func accountState() async throws -> SyncAccountState { try await transport.accountState() }

    /// Submit a Mac-bound request. Throws a classified error so the caller reports a
    /// specific reason instead of pretending the job was queued.
    func submit(_ request: QueueRequestPayload) async throws {
        _ = try await submitOrAdopt(request, lookupExisting: true)
    }

    /// Submit a Mac-bound request, or adopt an already-submitted remote record when `lookupExisting`
    /// is true (crash recovery with a pre-persisted request id). Never overwrites or duplicates an
    /// existing remote record.
    func submitOrAdopt(_ request: QueueRequestPayload, lookupExisting: Bool = true) async throws -> QueueRequestPayload {
        let engine = try await ensureEngine()
        if lookupExisting {
            do {
                if let existingRecord = try await engine.fetchRecord(named: request.recordName),
                   case .upsert(.queueRequest(let existing)) = try? IngestSyncCodec.decode(existingRecord) {
                    return existing
                }
            } catch SyncTransportError.zoneNotFound {
                // Zone does not exist yet; proceed to writeDirect which prepares it.
            } catch SyncTransportError.other(let code, _) where code == SyncTransportError.unsupportedOperationCode {
                // Legacy transport without single-record fetch.
            }
        }
        let write = SyncRecordWrite(
            recordName: request.recordName, recordType: IngestCloud.RecordType.queueRequest,
            fields: IngestSyncCodec.fields(for: request)
        )
        let outcomes = try await engine.writeDirect([write])
        if case .failed(let error)? = outcomes[request.recordName] { throw error }
        return request
    }

    /// Phone cancelled a queued request before the Mac started it. Reads the live server record
    /// and saves conditionally against its change tag so a Mac completion is never overwritten.
    func cancel(requestID: String) async throws {
        let engine = try await ensureEngine()
        let name = QueueRequestPayload.recordName(forID: requestID)
        for attempt in 0..<3 {
            guard let record = try await engine.fetchRecord(named: name),
                  let status = record.fields["status"]?.stringValue.flatMap(QueueRequestStatus.init(rawValue:)),
                  !status.isTerminal else { return }
            let write = SyncRecordWrite(
                recordName: name,
                recordType: IngestCloud.RecordType.queueRequest,
                fields: ["status": .string(QueueRequestStatus.cancelled.rawValue), "updatedAt": .date(Date())],
                expectedChangeTag: record.changeTag
            )
            let outcomes = try await engine.writeDirect([write])
            switch outcomes[name] {
            case .saved?:
                return
            case .failed(let error)? where error.isServerRecordChanged:
                if attempt == 2 {
                    if let latest = try await engine.fetchRecord(named: name),
                       let latestStatus = latest.fields["status"]?.stringValue.flatMap(QueueRequestStatus.init(rawValue:)),
                       latestStatus.isTerminal {
                        return
                    }
                    throw error
                }
                continue
            case .failed(let error)?:
                throw error
            case nil:
                return
            }
        }
    }

    private func write(device: DevicePayload, via engine: Engine) async throws {
        let write = SyncRecordWrite(
            recordName: device.recordName, recordType: IngestCloud.RecordType.device,
            fields: IngestSyncCodec.fields(for: device)
        )
        let outcomes = try await engine.writeDirect([write])
        if case .failed(let error)? = outcomes[device.recordName] { throw error }
    }
}

extension IngestSyncBridge {
    func currentDeviceID() -> String { deviceID() }

    func artifactCreationDates() -> [UUID: Date] {
        Dictionary(host.syncLibraryItems.map { ($0.id, $0.createdAt) }, uniquingKeysWith: { a, _ in a })
    }

    func adoptLedger(_ ledger: IngestSyncLedger) throws { try ledgerStore.replace(ledger) }
}
