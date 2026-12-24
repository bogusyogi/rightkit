#if DEBUG && !os(watchOS) // developer-only on-device measurement; never in a release build
import AVFoundation
import Foundation
import os

/// Launch-argument switches for ``SpeechBenchRunner`` and ``ComputePlanSummary``.
public struct SpeechBenchOptions: Sendable {
    public var arguments: [String]

    public init(arguments: [String] = ProcessInfo.processInfo.arguments) {
        self.arguments = arguments
    }

    public var isBenchRequested: Bool { arguments.contains("--asr-bench") }
    public var isComputePlanRequested: Bool { arguments.contains("--compute-plan") }
    public var includesLongDictation: Bool { arguments.contains("--asr-bench-long") }
    public var downloadsModelIfMissing: Bool { arguments.contains("--asr-bench-download") }

    public var delaySeconds: UInt64 {
        arguments
            .first(where: { $0.hasPrefix("--asr-bench-delay=") })?
            .split(separator: "=", maxSplits: 1)
            .last
            .flatMap({ UInt64($0) }) ?? 0
    }

    /// The model id following `--asr-model`.
    public var forcedModelID: String? { value(after: "--asr-model") }
    /// `cpu`, `cpugpu` or `all`, following `--compute-units`.
    public var forcedComputeUnits: String? { value(after: "--compute-units") }

    /// The `--asr-model` choice when it names a model, otherwise `fallback`.
    public func model<Model: RawRepresentable>(
        otherwise fallback: @autoclosure () -> Model
    ) -> Model where Model.RawValue == String {
        forcedModelID.flatMap(Model.init(rawValue:)) ?? fallback()
    }

    private func value(after flag: String) -> String? {
        guard let index = arguments.firstIndex(of: flag), index + 1 < arguments.count else { return nil }
        return arguments[index + 1]
    }
}

/// A sentence to synthesise and decode, with the fragments a correct transcript contains.
public struct SpeechBenchFixture: Sendable {
    public let id: String
    public let text: String
    public let expectedFragments: [String]

    public init(id: String, text: String, expectedFragments: [String]) {
        self.id = id
        self.text = text
        self.expectedFragments = expectedFragments
    }
}

public enum SpeechBenchError: LocalizedError {
    case emptySpeechAudio
    case modelNotReady
    case unsupportedSpeechBuffer

    public var errorDescription: String? {
        switch self {
        case .emptySpeechAudio:
            return "Speech synthesis did not produce audio."
        case .modelNotReady:
            return "The selected local model is not ready."
        case .unsupportedSpeechBuffer:
            return "Speech synthesis returned an unsupported audio buffer."
        }
    }
}

struct SpeechBenchReport: Codable {
    let generatedAt: String
    let appVersion: String
    let buildVersion: String
    let deviceModel: String
    let osVersion: String
    let selectedModel: String
    let modelDirectory: String
    var readyMarkerPresent: Bool
    var modelSetupMS: Double?
    var modelSetupPhase: String?
    var modelSetupDetail: String?
    let thermalStart: String
    var thermalEnd: String
    var warmMS: Double?
    var cases: [SpeechBenchCaseReport]
    var error: String?
}

struct SpeechBenchCaseReport: Codable {
    let id: String
    let prompt: String
    let audioSeconds: Double?
    let decodeMS: Double?
    let rtf: Double?
    let transcriptWordCount: Int
    let expectedFragments: [String]
    let missingFragments: [String]
    let transcript: String
    let error: String?
}

/// Warms a model and decodes synthesised fixtures, writing `latest.json` into `outputDirectory`. The
/// report holds the fixtures' text and their transcripts only.
public struct SpeechBenchRunner<Model: ModelSetupModel & SpeechRuntimeModelRepresenting> {
    private let model: Model
    private let shortName: String
    private let modelDirectory: URL
    private let outputDirectory: URL
    private let fixtures: [SpeechBenchFixture]
    private let options: SpeechBenchOptions
    private let runtime: SpeechRuntimeStore
    private let makeSetupController: @MainActor () -> ModelSetupController<Model>
    private let logSubsystem: String

    public init(
        model: Model,
        shortName: String,
        modelDirectory: URL,
        outputDirectory: URL,
        fixtures: [SpeechBenchFixture],
        options: SpeechBenchOptions = SpeechBenchOptions(),
        runtime: SpeechRuntimeStore,
        logSubsystem: String,
        makeSetupController: @escaping @MainActor () -> ModelSetupController<Model>
    ) {
        self.model = model
        self.shortName = shortName
        self.modelDirectory = modelDirectory
        self.outputDirectory = outputDirectory
        self.fixtures = fixtures
        self.options = options
        self.runtime = runtime
        self.logSubsystem = logSubsystem
        self.makeSetupController = makeSetupController
    }

    @MainActor
    public func run(status: @escaping @Sendable (String) -> Void) async throws -> URL {
        if options.delaySeconds > 0 {
            status("delaying \(options.delaySeconds)s for trace attach")
            try await Task.sleep(nanoseconds: options.delaySeconds * 1_000_000_000)
        }

        let fileManager = FileManager.default
        try fileManager.createDirectory(at: outputDirectory, withIntermediateDirectories: true)
        let outputURL = outputDirectory.appendingPathComponent("latest.json")
        let fixtureDirectory = outputDirectory.appendingPathComponent("Fixtures", isDirectory: true)
        try fileManager.createDirectory(at: fixtureDirectory, withIntermediateDirectories: true)

        var report = SpeechBenchReport(
            generatedAt: ISO8601DateFormatter().string(from: Date()),
            appVersion: Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "",
            buildVersion: Bundle.main.object(forInfoDictionaryKey: "CFBundleVersion") as? String ?? "",
            deviceModel: SpeechBenchSupport.deviceModel(),
            osVersion: ProcessInfo.processInfo.operatingSystemVersionString,
            selectedModel: model.modelID,
            modelDirectory: modelDirectory.path,
            readyMarkerPresent: CoreMLModelValidator.hasReadyMarker(at: modelDirectory),
            modelSetupMS: nil,
            modelSetupPhase: nil,
            modelSetupDetail: nil,
            thermalStart: SpeechBenchSupport.thermalState(),
            thermalEnd: "",
            warmMS: nil,
            cases: [],
            error: nil
        )
        try persist(report, to: outputURL)

        if !report.readyMarkerPresent, options.downloadsModelIfMissing {
            status("setup: download")
            let setupStart = CFAbsoluteTimeGetCurrent()
            let modelStore = makeSetupController()
            modelStore.selectModel(model)
            modelStore.setAllowsCellularModelDownloads(true)
            await modelStore.prepareModel()
            report.modelSetupMS = SpeechBenchSupport.elapsedMS(since: setupStart)
            report.modelSetupPhase = modelStore.phase.rawValue
            report.modelSetupDetail = modelStore.detail
            report.readyMarkerPresent = CoreMLModelValidator.hasReadyMarker(at: modelDirectory)
            report.thermalEnd = SpeechBenchSupport.thermalState()
            status("setup: \(modelStore.phase.rawValue), \(SpeechBenchSupport.formatMS(report.modelSetupMS ?? 0))")
            try persist(report, to: outputURL)
        }

        guard report.readyMarkerPresent else {
            report.error = "Missing \(CoreMLModelValidator.readyMarkerName) at \(modelDirectory.path)"
            report.thermalEnd = SpeechBenchSupport.thermalState()
            try persist(report, to: outputURL)
            throw SpeechBenchError.modelNotReady
        }

        status("model: \(shortName)")
        let warmStart = CFAbsoluteTimeGetCurrent()
        try await runtime.warm(model: model, at: modelDirectory)
        report.warmMS = SpeechBenchSupport.elapsedMS(since: warmStart)
        status("warm: \(SpeechBenchSupport.formatMS(report.warmMS ?? 0))")
        try persist(report, to: outputURL)

        let writer = SpeechBenchWriter()
        for fixture in fixtures {
            let audioURL = fixtureDirectory.appendingPathComponent("\(fixture.id).caf")
            do {
                status("synth: \(fixture.id)")
                try await writer.write(text: fixture.text, to: audioURL)
                let duration = try SpeechBenchSupport.audioDurationSeconds(audioURL)

                status("decode: \(fixture.id)")
                let decodeStart = CFAbsoluteTimeGetCurrent()
                let text = try await runtime.transcribe(
                    audioURL: audioURL,
                    model: model,
                    modelDirectory: modelDirectory
                )
                let decodeMS = SpeechBenchSupport.elapsedMS(since: decodeStart)
                let rtf = duration > 0 ? decodeMS / 1_000 / duration : 0
                let missing = SpeechBenchSupport.missingFragments(fixture.expectedFragments, in: text)
                report.cases.append(
                    SpeechBenchCaseReport(
                        id: fixture.id,
                        prompt: fixture.text,
                        audioSeconds: duration,
                        decodeMS: decodeMS,
                        rtf: rtf,
                        transcriptWordCount: SpeechBenchSupport.wordCount(text),
                        expectedFragments: fixture.expectedFragments,
                        missingFragments: missing,
                        transcript: text,
                        error: nil
                    )
                )
                status("\(fixture.id): \(SpeechBenchSupport.formatMS(decodeMS)), rtf \(String(format: "%.2f", rtf)), missing \(missing.count)")
            } catch {
                report.cases.append(
                    SpeechBenchCaseReport(
                        id: fixture.id,
                        prompt: fixture.text,
                        audioSeconds: nil,
                        decodeMS: nil,
                        rtf: nil,
                        transcriptWordCount: 0,
                        expectedFragments: fixture.expectedFragments,
                        missingFragments: fixture.expectedFragments,
                        transcript: "",
                        error: error.localizedDescription
                    )
                )
                report.error = error.localizedDescription
                status("\(fixture.id): error")
            }
            report.thermalEnd = SpeechBenchSupport.thermalState()
            try persist(report, to: outputURL)
        }

        report.thermalEnd = SpeechBenchSupport.thermalState()
        try persist(report, to: outputURL)
        Logger(subsystem: logSubsystem, category: "asr-bench")
            .info("ASR bench report written to \(outputURL.path, privacy: .public)")
        return outputURL
    }

    private func persist(_ report: SpeechBenchReport, to url: URL) throws {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
        try encoder.encode(report).write(to: url, options: [.atomic])
    }
}

enum SpeechBenchSupport {
    static func audioDurationSeconds(_ url: URL) throws -> Double {
        let file = try AVAudioFile(forReading: url)
        guard file.fileFormat.sampleRate > 0 else { return 0 }
        return Double(file.length) / file.fileFormat.sampleRate
    }

    static func elapsedMS(since start: CFAbsoluteTime) -> Double {
        (CFAbsoluteTimeGetCurrent() - start) * 1_000
    }

    static func formatMS(_ ms: Double) -> String {
        "\(Int(ms.rounded()))ms"
    }

    static func thermalState() -> String {
        switch ProcessInfo.processInfo.thermalState {
        case .nominal: return "nominal"
        case .fair: return "fair"
        case .serious: return "serious"
        case .critical: return "critical"
        @unknown default: return "unknown"
        }
    }

    static func deviceModel() -> String {
        var systemInfo = utsname()
        uname(&systemInfo)
        return Mirror(reflecting: systemInfo.machine).children.reduce(into: "") { result, element in
            guard let value = element.value as? Int8, value != 0 else { return }
            result.append(String(UnicodeScalar(UInt8(value))))
        }
    }

    static func missingFragments(_ fragments: [String], in text: String) -> [String] {
        let normalized = normalizedForFragmentMatch(text)
        return fragments.filter { !normalized.contains(normalizedForFragmentMatch($0)) }
    }

    static func normalizedForFragmentMatch(_ text: String) -> String {
        text.lowercased().reduce(into: "") { result, character in
            if character.isLetter || character.isNumber {
                result.append(character)
            } else if character.isWhitespace {
                if result.last != " " {
                    result.append(" ")
                }
            }
        }
        .trimmingCharacters(in: .whitespacesAndNewlines)
    }

    static func wordCount(_ text: String) -> Int {
        text.split { $0.isWhitespace || $0.isNewline }.count
    }
}

/// Synthesises a sentence to an audio file. One write at a time.
private final class SpeechBenchWriter: @unchecked Sendable {
    private final class State: @unchecked Sendable {
        var outputFile: AVAudioFile?
        var didWriteAudio = false
        var didResume = false
    }

    private let synthesizer = AVSpeechSynthesizer()

    func write(text: String, to url: URL) async throws {
        try? FileManager.default.removeItem(at: url)
        let utterance = AVSpeechUtterance(string: text)
        utterance.voice = AVSpeechSynthesisVoice(language: "en-US")
        utterance.rate = 0.46

        let state = State()
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, any Error>) in
            synthesizer.write(utterance) { [self] buffer in
                guard !state.didResume else { return }
                guard let pcmBuffer = buffer as? AVAudioPCMBuffer else {
                    state.didResume = true
                    synthesizer.stopSpeaking(at: .immediate)
                    continuation.resume(throwing: SpeechBenchError.unsupportedSpeechBuffer)
                    return
                }

                guard pcmBuffer.frameLength > 0 else {
                    state.didResume = true
                    if state.didWriteAudio {
                        continuation.resume()
                    } else {
                        continuation.resume(throwing: SpeechBenchError.emptySpeechAudio)
                    }
                    return
                }

                do {
                    if state.outputFile == nil {
                        state.outputFile = try AVAudioFile(forWriting: url, settings: pcmBuffer.format.settings)
                    }
                    try state.outputFile?.write(from: pcmBuffer)
                    state.didWriteAudio = true
                } catch {
                    state.didResume = true
                    synthesizer.stopSpeaking(at: .immediate)
                    continuation.resume(throwing: error)
                }
            }
        }
        // Close the file before the caller reads it.
        state.outputFile = nil
    }
}
#endif
