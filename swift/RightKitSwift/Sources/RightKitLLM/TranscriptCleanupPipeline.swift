/// A transcript's whole cleanup: the local engine for the chosen mode, and for the cleanup modes the
/// AI rewrite the engine's router picked, falling back to local cleanup.
public struct TranscriptCleanupPipeline {
    public struct Request {
        public var advancedCleanup: Bool
        public var aiEnabled: Bool
        public var isEntitled: @MainActor () async -> Bool
        public var select: @MainActor (_ source: String, _ mode: TranscriptRewriteMode) -> TranscriptPolishRun.Selection
        public var saveOutcome: @MainActor (String) -> Void

        public init(
            advancedCleanup: Bool,
            aiEnabled: Bool,
            isEntitled: @escaping @MainActor () async -> Bool,
            select: @escaping @MainActor (_ source: String, _ mode: TranscriptRewriteMode) -> TranscriptPolishRun.Selection,
            saveOutcome: @escaping @MainActor (String) -> Void
        ) {
            self.advancedCleanup = advancedCleanup
            self.aiEnabled = aiEnabled
            self.isEntitled = isEntitled
            self.select = select
            self.saveOutcome = saveOutcome
        }
    }

    private let core: CoreTextPolisher
    private let labels: TranscriptPolishRun.Labels

    public init(core: CoreTextPolisher, labels: TranscriptPolishRun.Labels) {
        self.core = core
        self.labels = labels
    }

    public func local(_ transcript: String, mode: TranscriptPolishMode) -> String {
        switch mode {
        case .raw, .command: TranscriptPolisher.apply(transcript, mode: mode)
        case .clean: core.apply(transcript, aggressive: false)
        case .polish: core.apply(transcript, aggressive: true)
        }
    }

    /// Raw and command text never reaches AI, and `prepare` is not called for it.
    @MainActor
    public func polish(
        _ transcript: String,
        mode: TranscriptPolishMode,
        prepare: @MainActor () -> Request,
        trace: @MainActor (String, [String: Any]) -> Void
    ) async -> (text: String, suffix: String) {
        if mode == .raw || mode == .command {
            return (local(transcript, mode: mode), "")
        }
        let routed = core.routeAITransform(transcript)
        let request = prepare()
        let localMode: TranscriptPolishMode = request.advancedCleanup ? .polish : .clean
        return await TranscriptPolishRun.run(
            enabled: request.aiEnabled,
            isEntitled: request.isEntitled,
            select: { request.select(routed.text, TranscriptRewriteMode(routed.mode)) },
            local: { local(routed.text, mode: localMode) },
            labels: labels,
            saveOutcome: request.saveOutcome,
            trace: trace
        )
    }
}

public extension TranscriptPolishRun.Selection {
    /// A provider reached over the network with the user's key.
    struct Cloud {
        public var providerID: String
        public var providerName: String
        public var hasConsent: @MainActor () -> Bool
        public var send: @MainActor () async throws -> String

        public init(
            providerID: String, providerName: String,
            hasConsent: @escaping @MainActor () -> Bool,
            send: @escaping @MainActor () async throws -> String
        ) {
            self.providerID = providerID
            self.providerName = providerName
            self.hasConsent = hasConsent
            self.send = send
        }
    }

    /// The on-device model when it is the chosen provider, else the cloud provider when there is a
    /// usable one, else local cleanup only. `cloud` is not asked for an on-device choice.
    @MainActor
    static func choose(
        onDeviceID: String?,
        onDevice: @escaping @MainActor () async throws -> String,
        cloud: @MainActor () -> Cloud?
    ) -> TranscriptPolishRun.Selection {
        if let onDeviceID {
            return .init(route: .onDevice(run: onDevice), providerID: onDeviceID)
        }
        guard let cloud = cloud() else { return .init(route: .localOnly) }
        return .init(
            route: .cloud(hasConsent: cloud.hasConsent, send: cloud.send),
            providerID: cloud.providerID,
            providerName: cloud.providerName
        )
    }
}
