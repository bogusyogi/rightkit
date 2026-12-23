#if !os(watchOS) // RightKitSpeech is iOS/macOS; the watch recorder is RightKitAudio
import Foundation

public struct SpeechNativeTextError: LocalizedError, Equatable, Sendable {
    public enum Kind: Equatable, Sendable {
        case conditioningRejected
        case detokenizationRejected(Int32)
        case invalidUTF8
    }

    public let kind: Kind
    public let errorDescription: String?

    public init(kind: Kind, errorDescription: String) {
        self.kind = kind
        self.errorDescription = errorDescription
    }
}

/// Conditioning and detokenization done by a native library the host links. This module owns the
/// checks around the calls; the host's closures own the symbols and the memory they return.
public struct SpeechNativeTextCore: Sendable {
    public struct Messages: Sendable {
        public var conditioningRejected: String
        public var detokenizationRejected: @Sendable (Int32) -> String
        public var invalidUTF8: String

        public init(conditioningRejected: String,
                    detokenizationRejected: @escaping @Sendable (Int32) -> String,
                    invalidUTF8: String) {
            self.conditioningRejected = conditioningRejected
            self.detokenizationRejected = detokenizationRejected
            self.invalidUTF8 = invalidUTF8
        }
    }

    public typealias Condition = @Sendable (_ samples: UnsafeMutableBufferPointer<Float>, _ sampleRate: UInt32) -> Bool
    /// `status` 0 is success. `bytes` is the UTF-8 result, empty for no text, nil when the library
    /// reported a length without a buffer.
    public typealias Detokenize = @Sendable (_ piecesJSON: Data) -> (status: Int32, bytes: Data?)

    private let conditionSamples: Condition
    private let detokenizeJSON: Detokenize
    private let messages: Messages

    public init(condition: @escaping Condition, detokenize: @escaping Detokenize, messages: Messages) {
        conditionSamples = condition
        detokenizeJSON = detokenize
        self.messages = messages
    }

    /// Returns `samples` untouched when empty or when the policy is `raw`.
    public func condition(_ samples: [Float], sampleRate: UInt32, policy: String) throws -> [Float] {
        guard !samples.isEmpty, policy.lowercased() != "raw" else { return samples }
        var conditioned = samples
        let accepted = conditioned.withUnsafeMutableBufferPointer { conditionSamples($0, sampleRate) }
        guard accepted else {
            throw SpeechNativeTextError(kind: .conditioningRejected, errorDescription: messages.conditioningRejected)
        }
        return conditioned
    }

    public func detokenize(_ pieces: [String]) throws -> String {
        let result = detokenizeJSON(try JSONEncoder().encode(pieces))
        guard result.status == 0 else {
            throw SpeechNativeTextError(
                kind: .detokenizationRejected(result.status),
                errorDescription: messages.detokenizationRejected(result.status))
        }
        guard let bytes = result.bytes, let text = String(data: bytes, encoding: .utf8) else {
            throw SpeechNativeTextError(kind: .invalidUTF8, errorDescription: messages.invalidUTF8)
        }
        return text
    }
}

/// The environment variables a host lets tune the Parakeet decoder.
public struct ParakeetEnvironmentKeys: Sendable {
    public var beamWidth: String
    public var emitReward: String
    public var disablePredictorCache: String

    public init(beamWidth: String, emitReward: String, disablePredictorCache: String) {
        self.beamWidth = beamWidth
        self.emitReward = emitReward
        self.disablePredictorCache = disablePredictorCache
    }
}

extension ParakeetOptions {
    /// Applies the overrides present in `environment`. The beam width is clamped to `1...8`; a
    /// negative or non-finite reward is ignored; the cache is on unless its disable key is set.
    public mutating func apply(environment: [String: String], keys: ParakeetEnvironmentKeys) {
        if let raw = environment[keys.beamWidth], let width = Int(raw.trimmingCharacters(in: .whitespaces)) {
            beamWidth = min(max(width, 1), 8)
        }
        if let raw = environment[keys.emitReward],
           let reward = Float(raw.trimmingCharacters(in: .whitespaces)), reward.isFinite, reward >= 0 {
            emitReward = reward
        }
        predictorCacheEnabled = environment[keys.disablePredictorCache] == nil
    }
}
#endif
