import Foundation

/// Lets the prepare step reach the session that runs it without keeping it alive.
@MainActor
private final class SessionReference<Prepared> {
    weak var session: WatchTranscriptionSession<Prepared>?
}

public extension WatchTranscriptionSession {
    /// The iPhone's session over `inbox`: decodes, polishes with the mode sent with the recording, saves
    /// under the recording's own session & date, then tells the Watch the outcome.
    static func phone<Decoded: Sendable, Engine: Sendable, Mode: RawRepresentable & Sendable>(
        inbox: WatchRecordingInbox,
        transport: @escaping @MainActor () -> any WatchMessageTransport,
        modeKey: String,
        messages: WatchTranscriptionMessages,
        modelRequiredMessage: String,
        notSavedMessage: String,
        emptyTranscript: Error,
        isNoSpeech: @escaping (Error) -> Bool,
        isModelRequired: @escaping @MainActor (Error) -> Bool,
        transcribe: @escaping @MainActor (URL) async throws -> Decoded,
        text: @escaping @MainActor (Decoded) -> String,
        engine: @escaping @MainActor (Decoded) -> (engine: Engine, name: String),
        takeModelWait: @escaping @MainActor () async -> Int,
        fallbackMode: @escaping @MainActor () -> Mode,
        polish: @escaping @MainActor (String, Mode) async -> String,
        save: @escaping @MainActor (_ transcript: Prepared, _ sessionID: String, _ createdAt: Date) -> Bool,
        trace: @escaping @MainActor (String, [String: Any]) -> Void
    ) -> WatchTranscriptionSession<Prepared>
    where Prepared == WatchPreparedTranscript<Engine>, Mode.RawValue == String {
        let owner = SessionReference<Prepared>()
        let session = WatchTranscriptionSession<Prepared>(
            storage: inbox.storage,
            modelRequiredMessage: modelRequiredMessage,
            notSavedMessage: notSavedMessage,
            isNoSpeech: isNoSpeech,
            prepare: { record, url, metadata in
                guard let live = owner.session else { throw CancellationError() }
                return try await live.prepare(
                    record,
                    metadata: metadata,
                    modeKey: modeKey,
                    transcribe: { try await transcribe(url) },
                    text: text,
                    isModelRequired: isModelRequired,
                    takeModelWait: takeModelWait,
                    emptyTranscript: emptyTranscript,
                    fallbackMode: fallbackMode,
                    polish: polish,
                    engine: engine
                )
            },
            commit: { record, prepared in
                save(prepared, record.transcriptSessionID, record.transcriptDate)
            },
            report: { outcome in
                guard let notice = WatchTranscriptionNotice(outcome, messages: messages) else { return }
                inbox.deliver(notice, transport: transport(), trace: { trace($0, $1) })
            }
        )
        owner.session = session
        return session
    }
}
