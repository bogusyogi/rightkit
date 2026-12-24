import Foundation
import RightKitStore

extension DictationFinalizeServices where EngineTag == TranscriptEngineTag {
    /// Services that read and save through a transcript ledger, under `sessionID`, and turn the
    /// session's ending into the message the host's system surface shows.
    public init<Phase: Sendable>(
        ledger: TranscriptLedger,
        sessionID: String,
        surfaceLabels: DictationSurfaceLabels,
        surfacePhases: DictationSurfacePhases<Phase>,
        endSurface: @escaping @MainActor (DictationSurfaceMessage<Phase>) async -> Void,
        takeDecodeTelemetry: @escaping @MainActor () async -> DictationDecodeTelemetry,
        trimOnsetResidue: @escaping @MainActor (String) -> String?,
        copy: @escaping @MainActor (String) -> Bool,
        polish: @escaping @MainActor (String) async -> (text: String, suffix: String),
        didSave: @escaping @MainActor () -> Void,
        mark: @escaping @MainActor (String, [String: Any]) -> Void,
        trace: @escaping @MainActor (String, [String: Any]) -> Void
    ) {
        self.init(
            takeDecodeTelemetry: takeDecodeTelemetry,
            trimOnsetResidue: trimOnsetResidue,
            endSurface: { await endSurface(surfaceLabels.message(for: $0, phases: surfacePhases)) },
            latestTranscript: { ledger.latestTranscript },
            copy: copy,
            polish: polish,
            save: { raw, polished, engine in
                ledger.saveLatestTranscript(
                    raw,
                    polishedText: polished,
                    dogfoodSessionID: sessionID,
                    engine: engine
                )
            },
            didSave: didSave,
            mark: mark,
            trace: trace
        )
    }
}
