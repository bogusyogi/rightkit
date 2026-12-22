import Foundation

/// The persisted outbound ledger, including the format written before `TransferLedger`.
public enum WatchCaptureLedger {
    public static let registrationGrace: TimeInterval = 3

    private struct LegacyPendingTransfer: Codable {
        let recording: WatchCaptureRecording
        var fileURL: URL
        var deliveryState: String?
        var awaitingSince: Date?
    }

    public static func load(_ data: Data?) -> TransferLedger<WatchCaptureRecording> {
        var ledger = TransferLedger<WatchCaptureRecording>(registrationGrace: registrationGrace)
        guard let data else { return ledger }
        if let decoded = try? JSONDecoder().decode([TransferLedgerEntry<WatchCaptureRecording>].self, from: data) {
            ledger = TransferLedger(entries: decoded, registrationGrace: registrationGrace)
        } else if let legacy = try? JSONDecoder().decode([LegacyPendingTransfer].self, from: data) {
            ledger = TransferLedger(
                entries: legacy.map { item in
                    TransferLedgerEntry(
                        id: item.recording.id.uuidString,
                        payload: item.recording,
                        fileName: item.recording.fileName,
                        state: item.deliveryState == "awaitingAcknowledgement" ? .awaitingAcknowledgement : .queued,
                        awaitingSince: item.awaitingSince
                    )
                },
                registrationGrace: registrationGrace
            )
        }
        return ledger
    }

    public static func snapshot(_ ledger: TransferLedger<WatchCaptureRecording>,
                                lastError: String?) -> WatchTransferSnapshot {
        let pendingCount = ledger.pendingCount
        if let lastError {
            return WatchTransferSnapshot(status: .failed(lastError, pending: pendingCount), pendingCount: pendingCount)
        }
        guard pendingCount > 0 else {
            return WatchTransferSnapshot(status: .idle, pendingCount: 0)
        }
        if ledger.entries.contains(where: { $0.state == .queued || $0.state == nil }) {
            return WatchTransferSnapshot(status: .queued(pendingCount), pendingCount: pendingCount)
        }
        return WatchTransferSnapshot(status: .awaitingAcknowledgement(pendingCount), pendingCount: pendingCount)
    }
}
