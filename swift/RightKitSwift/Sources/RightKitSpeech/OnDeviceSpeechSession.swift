#if !os(watchOS)
import Foundation

private actor SpeechWarmGate {
    static let shared = SpeechWarmGate()
    enum BeginResult {
        case shouldWarm
        case joined(Task<Void, Never>)
    }

    private var activeTask: Task<Void, Never>?

    func begin() -> BeginResult {
        if let activeTask { return .joined(activeTask) }
        return .shouldWarm
    }

    func setActiveTask(_ task: Task<Void, Never>) {
        activeTask = task
    }

    func finish() {
        activeTask = nil
    }
}

/// Gates decoding on an installed model, warms it once at a time, and wraps decode failures.
public struct OnDeviceSpeechSession<Model: SpeechRuntimeModelRepresenting>: Sendable {
    public enum WarmOutcome: Sendable {
        case warmed
        case joinedInFlight
        case skipped
    }

    private let runtime: SpeechRuntimeStore
    public let selectedModel: @Sendable () -> Model
    private let directory: @Sendable (Model) -> URL
    private let modelRequired: @Sendable () -> any Error
    private let decodeFailed: @Sendable (Error) -> any Error
    private let record: @Sendable (String, [String: Any]) -> Void
    private let isReady: @Sendable (URL) -> Bool

    public init(
        runtime: SpeechRuntimeStore,
        selectedModel: @escaping @Sendable () -> Model,
        modelDirectory: @escaping @Sendable (Model) -> URL,
        modelRequired: @escaping @Sendable () -> any Error,
        decodeFailed: @escaping @Sendable (Error) -> any Error,
        record: @escaping @Sendable (String, [String: Any]) -> Void = { _, _ in },
        isReady: @escaping @Sendable (URL) -> Bool = { CoreMLModelValidator.hasReadyMarker(at: $0) }
    ) {
        self.runtime = runtime
        self.selectedModel = selectedModel
        directory = modelDirectory
        self.modelRequired = modelRequired
        self.decodeFailed = decodeFailed
        self.record = record
        self.isReady = isReady
    }

    public var modelDirectory: URL { directory(selectedModel()) }

    public var needsModel: Bool { !isReady(modelDirectory) }

    @discardableResult
    public func warm() async -> WarmOutcome {
        let directory = modelDirectory
        guard isReady(directory) else { return .skipped }
        switch await SpeechWarmGate.shared.begin() {
        case .joined(let task):
            await task.value
            return .joinedInFlight
        case .shouldWarm:
            let model = selectedModel()
            let runtime = self.runtime
            let record = self.record
            let task = Task.detached(priority: .userInitiated) {
                try? await runtime.warm(model: model, at: directory)
                if let primeMS = await runtime.takeLastPrimeMS() {
                    record("model_prime_ready", [
                        "model": "\(model)",
                        "prime_ms": primeMS,
                    ])
                }
            }
            await SpeechWarmGate.shared.setActiveTask(task)
            await task.value
            await SpeechWarmGate.shared.finish()
            return .warmed
        }
    }

    public func prepare() async throws {
        let directory = modelDirectory
        guard isReady(directory) else { throw modelRequired() }
        try await runtime.warm(model: selectedModel(), at: directory)
    }

    public func decode(
        _ work: (_ model: Model, _ modelDirectory: URL) async throws -> String
    ) async throws -> (text: String, model: Model) {
        let directory = modelDirectory
        guard isReady(directory) else { throw modelRequired() }
        let model = selectedModel()
        do {
            return (try await work(model, directory), model)
        } catch {
            throw decodeFailed(error)
        }
    }

    /// Decodes a recorded file with the selected model. `vocabulary` is read once the model is known to be installed.
    public func transcribe(
        audioURL: URL, vocabulary: () -> [String]
    ) async throws -> (text: String, model: Model) {
        let runtime = self.runtime
        return try await decode { model, directory in
            try await runtime.transcribe(
                audioURL: audioURL, model: model, modelDirectory: directory, vocabulary: vocabulary())
        }
    }

    /// Decodes mono 16 kHz samples already held in memory.
    public func transcribe(
        samples: [Float], vocabulary: () -> [String]
    ) async throws -> (text: String, model: Model) {
        let runtime = self.runtime
        return try await decode { model, directory in
            try await runtime.transcribe(
                samples: samples, model: model, modelDirectory: directory, vocabulary: vocabulary())
        }
    }

    /// Decodes one disjoint capture window.
    public func transcribeStaticWindow(
        samples: [Float], alreadyConditioned: Bool = false, generation: UInt64? = nil,
        vocabulary: () -> [String]
    ) async throws -> (text: String, model: Model) {
        let runtime = self.runtime
        return try await decode { model, directory in
            try await runtime.transcribeStaticWindow(
                samples: samples, model: model, modelDirectory: directory, vocabulary: vocabulary(),
                alreadyConditioned: alreadyConditioned, generation: generation)
        }
    }

    /// Starts warming in the background; `observing` brackets the warm for the host.
    public func triggerWarm(
        source: String,
        observing: (begin: @MainActor () -> Void, end: @MainActor () -> Void)? = nil
    ) {
        Task.detached(priority: .userInitiated) {
            guard !needsModel else { return }
            record("model_warm_requested", ["source": source])
            if let observing {
                await observing.begin()
            }
            let startedAt = Date()
            let outcome = await warm()
            let elapsedMs = Int(Date().timeIntervalSince(startedAt) * 1_000)
            if let observing {
                await observing.end()
            }
            switch outcome {
            case .joinedInFlight:
                record("model_warm_joined", [
                    "source": source,
                    "elapsed_ms": elapsedMs,
                ])
            case .warmed, .skipped:
                record("model_warm_finished", [
                    "source": source,
                    "elapsed_ms": elapsedMs,
                    "joined_in_flight": false,
                ])
            }
        }
    }
}

extension SpeechDecodeDiagnostics {
    public var traceFields: [String: Any] {
        var fields: [String: Any] = [
            "decode_model": model,
            "decode_elapsed_ms": elapsedMS,
            "decode_phase_breakdown": phaseBreakdown,
            "decode_shape_note": shapeNote,
        ]
        if let outputEmpty {
            fields["decode_output_empty"] = outputEmpty
        }
        if let sampleCount {
            fields["decode_sample_count"] = sampleCount
        }
        return fields
    }
}
#endif
