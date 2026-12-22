#if os(watchOS)
import Foundation
@preconcurrency import WatchConnectivity

/// Owns the watch's outbound ledger. Audio is deleted only after the phone acknowledges it or the
/// user discards it. All mutable state is guarded by `stateLock`.
public final class WatchCaptureTransfer: NSObject, WCSessionDelegate, @unchecked Sendable {
    private let configuration: WatchCaptureConfiguration
    private let journal: WatchCaptureJournal
    private let library: WatchCaptureLibrary
    private let acknowledgedFiles: BoundedStringLog
    private let processingResults: BoundedStringLog
    private let stateLock = NSRecursiveLock()
    private var pending: TransferLedger<WatchCaptureRecording>
    private var activeTransfers: [String: WCSessionFileTransfer] = [:]
    private var lastError: String?
    public var onStateChange: (@Sendable (WatchTransferSnapshot) -> Void)?
    public var onModesChange: (@Sendable ([WatchCaptureMode]) -> Void)?
    public var onProcessingResult: (@Sendable (WatchProcessingResult) -> Void)?

    public var snapshot: WatchTransferSnapshot {
        stateLock.lock()
        defer { stateLock.unlock() }
        return WatchCaptureLedger.snapshot(pending, lastError: lastError)
    }

    public init(configuration: WatchCaptureConfiguration) {
        self.configuration = configuration
        journal = WatchCaptureJournal(keys: configuration.keys)
        library = WatchCaptureLibrary(keys: configuration.keys, directoryName: configuration.directoryName)
        acknowledgedFiles = BoundedStringLog(key: configuration.keys.acknowledgedFiles)
        processingResults = BoundedStringLog(key: configuration.keys.processingResults)
        pending = WatchCaptureLedger.load(UserDefaults.standard.data(forKey: configuration.keys.pendingTransfers))
        super.init()
        persistPending()
        sweepAcknowledgedOrphans()
    }

    private func record(_ event: String, fields: [String: Any] = [:]) {
        configuration.telemetry.record(event, fields)
    }

    private func modeStore() -> WatchCaptureModeStore { WatchCaptureModeStore(keys: configuration.keys) }

    public func activate() {
        stateLock.lock()
        defer { stateLock.unlock() }
        guard WCSession.isSupported() else {
            record("session_unsupported")
            return
        }
        sweepAcknowledgedOrphans()
        WCSession.default.delegate = self
        WCSession.default.activate()
        let store = modeStore()
        store.replaceModes(from: WCSession.default.receivedApplicationContext)
        configuration.telemetry.setTransferEnabled(
            WCSession.default.receivedApplicationContext[configuration.telemetryEnabledKey] as? Bool == true
        )
        onModesChange?(store.modes)
        publish()
    }

    public func refresh() {
        stateLock.lock()
        defer { stateLock.unlock() }
        let session = WCSession.default
        guard session.activationState == .activated else { return }
        reconcileReceipts(through: session)
        flushIfReady()
    }

    public func enqueue(recording: WatchCaptureRecording, fileURL: URL) {
        stateLock.lock()
        defer { stateLock.unlock() }
        if !pending.contains(recording.id.uuidString) {
            _ = pending.enqueue(TransferLedgerEntry(
                id: recording.id.uuidString,
                payload: recording,
                fileName: recording.fileName
            ))
            persistPending()
        }
        lastError = nil
        record("transfer_queued", fields: [
            "recording_id": recording.id.uuidString,
            "pending": pending.pendingCount,
            "bytes": recording.byteCount,
        ])
        publish()
        guard WCSession.isSupported() else { return }
        flushIfReady()
    }

    public func isPending(recordingID: UUID) -> Bool {
        stateLock.lock()
        defer { stateLock.unlock() }
        return pending.contains(recordingID.uuidString)
    }

    public func discard(recordingID: UUID, fileURL: URL) throws {
        stateLock.lock()
        defer { stateLock.unlock() }
        let id = recordingID.uuidString
        let outstanding = WCSession.default.outstandingFileTransfers.filter {
            ($0.file.metadata?["id"] as? String) == id
        }
        var cancellationHandles = outstanding
        if let active = activeTransfers.removeValue(forKey: id),
           !cancellationHandles.contains(where: { $0 === active }) {
            cancellationHandles.append(active)
        }
        for transfer in cancellationHandles {
            transfer.cancel()
        }

        let removedItems = pending.remove(id: id)
        if !removedItems.isEmpty {
            persistPending()
        }

        do {
            if FileManager.default.fileExists(atPath: fileURL.path) {
                try FileManager.default.removeItem(at: fileURL)
            }
        } catch {
            pending.restore(removedItems)
            persistPending()
            lastError = error.localizedDescription
            publish()
            flushIfReady()
            throw error
        }

        lastError = nil
        record("transfer_discarded", fields: [
            "recording_id": id,
            "pending": pending.pendingCount,
        ])
        publish()
    }

    private static let recoveryTelemetryInterval: TimeInterval = 6 * 3600
    private var lastPublishedListSignature: String?

    public func pendingItems() -> [WatchPendingItem] {
        stateLock.lock()
        defer { stateLock.unlock() }
        return pending.entries.map {
            WatchPendingItem(
                id: $0.id,
                startedAt: $0.payload.startedAt,
                duration: $0.payload.duration,
                byteCount: $0.payload.byteCount
            )
        }.sorted { $0.startedAt < $1.startedAt }
    }

    public func admitsNewRecording() -> Bool {
        let bytes = pendingItems().reduce(Int64(0)) { $0 + $1.byteCount }
        let admitted = configuration.pendingPolicy.admitsNewRecording(unsentBytes: bytes)
        if !admitted {
            record("recording_refused_storage_cap", fields: [
                "pending": pendingItems().count,
                "bytes": bytes,
                "cap_bytes": configuration.pendingPolicy.capBytes,
                "severity": "loud",
            ])
        }
        return admitted
    }

    @discardableResult
    public func purge(ids: [String], reason: String) -> [String] {
        stateLock.lock()
        defer { stateLock.unlock() }
        var removed: [String] = []
        for id in configuration.pendingPolicy.purgeTargets(requested: ids, pending: pendingItems()) {
            guard let entry = pending.entries.first(where: { $0.id == id }),
                  let uuid = UUID(uuidString: id) else { continue }
            let url = library.url(fileName: entry.fileName)
            if (try? discard(recordingID: uuid, fileURL: url)) != nil { removed.append(id) }
        }
        record("unsent_recordings_purged", fields: [
            "reason": reason,
            "count": removed.count,
            "pending": pending.pendingCount,
        ])
        return removed
    }

    @discardableResult
    public func purgeAllUnsentIfEligible(now: Date = Date()) -> Int {
        let items = pendingItems()
        guard configuration.pendingPolicy.escapeHatchAvailable(items, now: now) else { return 0 }
        return purge(ids: items.map(\.id), reason: "watch_escape_hatch").count
    }

    private func retry(ids: [String]) {
        stateLock.lock()
        defer { stateLock.unlock() }
        for id in configuration.pendingPolicy.purgeTargets(requested: ids, pending: pendingItems()) {
            _ = pending.rollback(id: id)
        }
        persistPending()
        record("unsent_recordings_retry_requested", fields: ["count": ids.count])
        publish()
        flushIfReady()
    }

    private func handlePendingCommand(_ payload: [String: Any]) {
        stateLock.lock()
        defer { stateLock.unlock() }
        if let ids = payload[configuration.pendingKeys.retry] as? [String] { retry(ids: ids) }
        if let ids = payload[configuration.pendingKeys.purge] as? [String] {
            let removed = purge(ids: ids, reason: "phone_purge")
            sendToPhone([configuration.pendingKeys.purged: removed])
        }
        if payload[configuration.pendingKeys.listRequest] != nil {
            lastPublishedListSignature = nil
            publish()
        }
    }

    private func sendToPhone(_ payload: [String: Any]) {
        let session = WCSession.default
        guard session.activationState == .activated else { return }
        _ = DualPathSender(transport: WCSessionTransport(session: session)).send(payload)
    }

    private func publishPendingListAndRecovery() {
        let items = pendingItems()
        let signature = items.map(\.id).joined(separator: ",")
        let session = WCSession.default
        if signature != lastPublishedListSignature, session.activationState == .activated {
            lastPublishedListSignature = signature
            try? session.updateApplicationContext([
                configuration.pendingKeys.list: items.map(\.wire),
                configuration.pendingKeys.listUpdated: Date().timeIntervalSince1970,
            ])
        }
        let now = Date()
        guard configuration.pendingPolicy.needsRecoveryPrompt(items, now: now) else { return }
        let defaults = UserDefaults.standard
        let last = defaults.double(forKey: configuration.keys.lastRecoveryTelemetry)
        guard now.timeIntervalSince1970 - last >= Self.recoveryTelemetryInterval else { return }
        defaults.set(now.timeIntervalSince1970, forKey: configuration.keys.lastRecoveryTelemetry)
        let summary = configuration.pendingPolicy.summary(items, now: now)
        let reachable = defaults.double(forKey: configuration.keys.lastReachable)
        record("unsent_recordings_waiting", fields: [
            "count": summary.count,
            "oldest_age_s": Int(summary.oldestAge),
            "bytes": summary.bytes,
            "last_reachable_at": reachable > 0
                ? ISO8601DateFormatter().string(from: Date(timeIntervalSince1970: reachable))
                : "never",
        ])
    }

    private func noteReachable(_ session: WCSession) {
        if session.isReachable {
            UserDefaults.standard.set(Date().timeIntervalSince1970, forKey: configuration.keys.lastReachable)
        }
    }

    private func flushIfReady() {
        stateLock.lock()
        defer { stateLock.unlock() }
        let session = WCSession.default
        guard session.activationState == .activated else { return }
        let outstandingTransfers = session.outstandingFileTransfers
        let outstandingIDs = Set(outstandingTransfers.compactMap {
            $0.file.metadata?["id"] as? String
        })
        for transfer in outstandingTransfers {
            if let id = transfer.file.metadata?["id"] as? String {
                activeTransfers[id] = transfer
            }
        }
        for id in Array(activeTransfers.keys) where !outstandingIDs.contains(id) {
            guard let item = pending.entries.first(where: { $0.id == id }),
                  let awaitingSince = item.awaitingSince,
                  Date().timeIntervalSince(awaitingSince) < pending.registrationGrace else {
                activeTransfers.removeValue(forKey: id)
                continue
            }
        }
        let activeIDs = outstandingIDs.union(activeTransfers.keys)
        let dispatch = pending.claimDispatches(
            now: Date(),
            activeIDs: activeIDs,
            fileExists: { entry in
                let url = self.library.url(fileName: entry.fileName)
                return FileManager.default.fileExists(atPath: url.path)
            }
        )
        for id in dispatch.missingFiles {
            lastError = configuration.messages.savedAudioUnavailable
        }
        for item in dispatch.dispatches {
            guard let entry = pending.entries.first(where: { $0.id == item.id }) else { continue }
            let fileURL = library.url(fileName: entry.fileName)
            let transfer = session.transferFile(fileURL, metadata: entry.payload.transferMetadata)
            activeTransfers[item.id] = transfer
            record(item.isRetry ? "transfer_retry" : "transfer_started", fields: [
                "recording_id": item.id,
                "pending": pending.pendingCount,
            ])
        }
        persistPending()
        publish()
    }

    public func sendWakeHint(phase: String) {
        let session = WCSession.default
        guard session.activationState == .activated, session.isReachable else { return }
        WCSessionTransport(session: session).sendMessage(
            [configuration.delivery.keys.wakeHint: phase],
            onError: { _ in }
        )
    }

    private func persistPending() {
        stateLock.lock()
        defer { stateLock.unlock() }
        guard let data = pending.encoded() else { return }
        UserDefaults.standard.set(data, forKey: configuration.keys.pendingTransfers)
    }

    public func session(
        _ session: WCSession,
        activationDidCompleteWith activationState: WCSessionActivationState,
        error: Error?
    ) {
        stateLock.lock()
        defer { stateLock.unlock() }
        guard error == nil, activationState == .activated else {
            lastError = error?.localizedDescription
            record("session_activation_failed", fields: [
                "state": activationState.rawValue,
                "error": error?.localizedDescription ?? "unknown",
            ])
            publish()
            return
        }
        noteReachable(session)
        record("session_activated", fields: ["pending": pending.pendingCount])
        configuration.telemetry.flushPending()
        restoreOutstandingTransfers(from: session)
        reconcileReceipts(through: session)
        flushIfReady()
    }

    public func sessionReachabilityDidChange(_ session: WCSession) {
        stateLock.lock()
        defer { stateLock.unlock() }
        guard session.activationState == .activated else { return }
        noteReachable(session)
        record("session_reachability_changed", fields: [
            "reachable": session.isReachable,
            "pending": pending.pendingCount,
        ])
        configuration.telemetry.flushPending()
        reconcileReceipts(through: session)
        flushIfReady()
    }

    private func reconcileReceipts(through session: WCSession) {
        stateLock.lock()
        defer { stateLock.unlock() }
        guard session.isReachable, pending.pendingCount > 0 else { return }
        let ids = pending.entries.map(\.id)
        for requested in WatchReceipts.queryChunks(ids) {
            let keys = configuration.delivery.keys
            session.sendMessage([keys.receiptQuery: requested], replyHandler: { [weak self] reply in
                self?.stateLock.lock()
                defer { self?.stateLock.unlock() }
                guard let acknowledged = reply[keys.receipts] as? [String] else { return }
                for id in WatchReceipts.confirmed(requested: requested, received: Set(acknowledged)) {
                    self?.handleAcknowledgement([keys.acknowledgement: id])
                }
            }, errorHandler: { _ in })
        }
    }

    public func session(_ session: WCSession, didReceiveUserInfo userInfo: [String: Any] = [:]) {
        stateLock.lock()
        defer { stateLock.unlock() }
        if userInfo["modes"] != nil {
            let store = modeStore()
            store.replaceModes(from: userInfo)
            onModesChange?(store.modes)
        }
        handlePendingCommand(userInfo)
        handleAcknowledgement(userInfo)
        handleRollback(userInfo)
        handleProcessingResult(userInfo)
    }

    public func session(_ session: WCSession, didReceiveMessage message: [String: Any]) {
        stateLock.lock()
        defer { stateLock.unlock() }
        handlePendingCommand(message)
        handleAcknowledgement(message)
        handleRollback(message)
        handleProcessingResult(message)
    }

    public func session(_ session: WCSession, didReceiveApplicationContext applicationContext: [String: Any]) {
        stateLock.lock()
        defer { stateLock.unlock() }
        let store = modeStore()
        store.replaceModes(from: applicationContext)
        configuration.telemetry.setTransferEnabled(applicationContext[configuration.telemetryEnabledKey] as? Bool == true)
        onModesChange?(store.modes)
    }

    public func session(
        _ session: WCSession,
        didFinish fileTransfer: WCSessionFileTransfer,
        error: Error?
    ) {
        stateLock.lock()
        defer { stateLock.unlock() }
        guard let id = fileTransfer.file.metadata?["id"] as? String else { return }
        if let current = activeTransfers[id], current !== fileTransfer { return }
        if activeTransfers[id] === fileTransfer {
            activeTransfers.removeValue(forKey: id)
        }
        if let error {
            pending.transportFinished(id: id, failed: true)
            lastError = error.localizedDescription
            record("transfer_failed", fields: [
                "recording_id": id,
                "pending": pending.pendingCount,
                "error": error.localizedDescription,
            ])
        } else {
            pending.transportFinished(id: id, failed: false)
            lastError = nil
            record("transfer_completed", fields: [
                "recording_id": id,
                "pending": pending.pendingCount,
            ])
        }
        persistPending()
        publish()
    }

    private func restoreOutstandingTransfers(from session: WCSession) {
        stateLock.lock()
        defer { stateLock.unlock() }
        let outstandingIDs = Set(session.outstandingFileTransfers.compactMap {
            $0.file.metadata?["id"] as? String
        })
        for transfer in session.outstandingFileTransfers {
            if let id = transfer.file.metadata?["id"] as? String {
                activeTransfers[id] = transfer
            }
        }
        pending.restoreOutstanding(outstandingIDs)
        persistPending()
    }

    private func handleAcknowledgement(_ payload: [String: Any]) {
        stateLock.lock()
        defer { stateLock.unlock() }
        let keys = configuration.delivery.keys
        guard let acknowledgedID = payload[keys.acknowledgement] as? String,
              let item = pending.entries.first(where: { $0.id == acknowledgedID }) else { return }
        let fileURL = library.url(fileName: item.fileName)
        acknowledgedFiles.remember(item.fileName)
        activeTransfers.removeValue(forKey: acknowledgedID)
        _ = pending.acknowledge(id: acknowledgedID)
        try? FileManager.default.removeItem(at: fileURL)
        lastError = nil
        persistPending()
        record("transfer_acknowledged", fields: [
            "recording_id": acknowledgedID,
            "pending": pending.pendingCount,
        ])
        publish()
    }

    private func sweepAcknowledgedOrphans() {
        stateLock.lock()
        defer { stateLock.unlock() }
        let names = Set(acknowledgedFiles.all)
        guard !names.isEmpty else { return }
        let directory = library.documents.appendingPathComponent(configuration.directoryName, isDirectory: true)
        guard let files = try? FileManager.default.contentsOfDirectory(at: directory, includingPropertiesForKeys: nil) else { return }
        let pendingNames = Set(pending.entries.map(\.fileName))
        for file in files where names.contains(file.lastPathComponent) && !pendingNames.contains(file.lastPathComponent) {
            try? FileManager.default.removeItem(at: file)
        }
    }

    private func handleRollback(_ payload: [String: Any]) {
        stateLock.lock()
        defer { stateLock.unlock() }
        let keys = configuration.delivery.keys
        guard let recordingID = payload[keys.rollback] as? String else { return }
        let reason = payload[keys.rollbackReason] as? String ?? "unknown"
        guard pending.contains(recordingID) else {
            record("transfer_rollback_unknown", fields: [
                "recording_id": recordingID,
                "reason": reason,
            ])
            return
        }
        _ = pending.rollback(id: recordingID)
        lastError = reason
        persistPending()
        record("transfer_rolled_back", fields: [
            "recording_id": recordingID,
            "reason": reason,
            "pending": pending.pendingCount,
        ])
        publish()
        flushIfReady()
    }

    private func handleProcessingResult(_ payload: [String: Any]) {
        stateLock.lock()
        defer { stateLock.unlock() }
        guard let result = payload[configuration.delivery.processingResultKey] as? [String: Any],
              let recordingID = result["recordingID"] as? String,
              let succeeded = result["succeeded"] as? Bool,
              let message = result["message"] as? String else { return }
        guard journal.shouldAcceptProcessingResult(recordingID: recordingID) else {
            record("processing_result_stale", fields: [
                "recording_id": recordingID,
            ])
            return
        }
        let preview = (result["preview"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
        let fingerprint = "\(recordingID)|\(succeeded)|\(message)|\(preview ?? "")"
        guard processingResults.insertIfNew(fingerprint) else { return }
        let bounded = preview.flatMap {
            $0.isEmpty ? nil : String($0.prefix(configuration.delivery.transcriptPreviewCharacterLimit))
        }
        journal.saveProcessingResult(WatchProcessingResultRecord(
            recordingID: recordingID, succeeded: succeeded, message: message, preview: bounded
        ))
        record(succeeded ? "processing_succeeded" : "processing_failed", fields: [
            "recording_id": recordingID,
            "result": succeeded ? "success" : "failure",
        ])
        onProcessingResult?(WatchProcessingResult(
            recordingID: recordingID, succeeded: succeeded, message: message, preview: bounded
        ))
    }

    private func publish() {
        stateLock.lock()
        defer { stateLock.unlock() }
        onStateChange?(snapshot)
        publishPendingListAndRecovery()
    }

}
#endif
