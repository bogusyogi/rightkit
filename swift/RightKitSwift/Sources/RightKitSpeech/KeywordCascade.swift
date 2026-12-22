#if !os(watchOS) // RightKitSpeech is iOS/macOS; the watch recorder is RightKitAudio
import Foundation

/// One streaming keyword-spotter session. The host implements it over its own spotter library; this module
/// links none. Calls are made only from the thread that calls ``KeywordCascade``.
public protocol KeywordSpotterStream: AnyObject {
    /// Feeds `count` mono samples. False when the spotter rejects them.
    func accept(_ samples: UnsafePointer<Float>?, count: Int32) -> Bool
    /// 1 when a decode step is ready, 0 when not, negative on failure.
    func readiness() -> Int32
    /// Runs one decode step. False on failure.
    func decode() -> Bool
    /// The current result as UTF-8 JSON with `keyword` and `timestamps`, or nil when the spotter returns none.
    func resultJSON() -> Data?
}

/// The command keyword the confirm pass accepted, and where the wake keyword began.
public struct KeywordCascadeHit: Equatable, Sendable {
    public let command: String
    public let wakeStartSample: Int

    public init(command: String, wakeStartSample: Int) {
        self.command = command
        self.wakeStartSample = wakeStartSample
    }
}

public struct KeywordCascadeError: LocalizedError, Equatable, Sendable {
    public let message: String
    public var errorDescription: String? { message }

    public init(message: String) { self.message = message }
}

/// The keywords the cascade listens for, and its sample timings.
public struct KeywordCascadeConfiguration: Sendable {
    public var wakeKeyword: String
    public var commandKeywords: Set<String>
    public var sampleRate = 16_000
    public var decodeStep = 800
    /// Audio before the wake keyword that the confirm pass replays.
    public var confirmContext = 32_000
    /// Audio after the wake keyword within which a command must be confirmed.
    public var confirmTimeout = 24_000
    public var maxKeywordSpanSeconds: Float = 2.0
    public var maxDecodeSteps = 4096

    public init(wakeKeyword: String, commandKeywords: Set<String>) {
        self.wakeKeyword = wakeKeyword
        self.commandKeywords = commandKeywords
    }
}

/// Two-stage wake/confirm keyword cascade over bounded audio: a wake spotter hears every sample, and each new
/// wake candidate replays recent audio into a fresh confirm stream that must name a command in time.
/// Not thread-safe; the host serialises access.
public final class KeywordCascade {
    private struct KeywordResult {
        let keyword: String
        let timestamps: [Float]
    }

    private let configuration: KeywordCascadeConfiguration
    private let makeWakeStream: () -> (any KeywordSpotterStream)?
    private let makeConfirmStream: () -> (any KeywordSpotterStream)?
    private var wakeStream: (any KeywordSpotterStream)?
    private var confirmStream: (any KeywordSpotterStream)?
    private var wakePending: [Float] = []
    private var confirmPending: [Float] = []
    private var ring: [Float] = []
    private var ringStart = 0
    private var liveTotal = 0
    private var wakeAccepted = 0
    private var confirmAccepted = 0
    private var wakeNextDecode = 0
    private var confirmNextDecode = 0
    private var confirmOrigin = 0
    private var candidateStart = 0
    private var candidateEnd = 0
    private var hasCandidate = false
    private var latched = false

    private var ringCapacity: Int {
        configuration.confirmContext + configuration.confirmTimeout + configuration.sampleRate
    }

    public init(
        configuration: KeywordCascadeConfiguration,
        makeWakeStream: @escaping () -> (any KeywordSpotterStream)?,
        makeConfirmStream: @escaping () -> (any KeywordSpotterStream)?
    ) throws {
        self.configuration = configuration
        self.makeWakeStream = makeWakeStream
        self.makeConfirmStream = makeConfirmStream
        try resetCascade()
    }

    public func reset() {
        try? resetCascade()
    }

    /// Returns a hit once; after it the cascade ignores audio until ``reset()``. A spotter failure yields nil.
    public func consume(_ samples: [Float]) -> KeywordCascadeHit? {
        guard let command = try? consumeCascade(samples) else { return nil }
        return KeywordCascadeHit(command: command.keyword, wakeStartSample: candidateStart)
    }

    private func resetCascade() throws {
        wakeStream = nil
        confirmStream = nil
        guard let stream = makeWakeStream() else {
            throw KeywordCascadeError(message: "Could not create Rust wake stream.")
        }
        wakeStream = stream
        wakePending.removeAll(keepingCapacity: true)
        confirmPending.removeAll(keepingCapacity: true)
        ring.removeAll(keepingCapacity: true)
        ringStart = 0
        liveTotal = 0
        wakeAccepted = 0
        confirmAccepted = 0
        confirmOrigin = 0
        wakeNextDecode = configuration.decodeStep
        confirmNextDecode = 0
        candidateStart = 0
        candidateEnd = 0
        hasCandidate = false
        latched = false
    }

    private func acceptBounded(
        _ stream: (any KeywordSpotterStream)?,
        pending: inout [Float],
        accepted: inout Int,
        nextDecode: inout Int
    ) throws -> KeywordResult? {
        guard let stream else { throw KeywordCascadeError(message: "Rust keyword stream is missing.") }
        var first: KeywordResult?
        var consumed = 0
        while pending.count - consumed >= nextDecode - accepted {
            let needed = nextDecode - accepted
            let ok = pending.withUnsafeBufferPointer { buffer in
                stream.accept(buffer.baseAddress.map { $0 + consumed }, count: Int32(needed))
            }
            guard ok else { throw KeywordCascadeError(message: "Rust keyword stream rejected audio.") }
            consumed += needed
            accepted = nextDecode
            var steps = 0
            while true {
                let ready = stream.readiness()
                guard ready >= 0 else { throw KeywordCascadeError(message: "Rust keyword readiness check failed.") }
                guard ready == 1 else { break }
                guard stream.decode() else {
                    throw KeywordCascadeError(message: "Rust keyword decode failed.")
                }
                steps += 1
                if steps > configuration.maxDecodeSteps {
                    throw KeywordCascadeError(message: "Rust keyword decode did not converge.")
                }
                let result = try parseResult(stream)
                if let result, first == nil { first = result }
            }
            nextDecode += configuration.decodeStep
        }
        if consumed > 0 { pending.removeFirst(consumed) }
        return first
    }

    private func parseResult(_ stream: any KeywordSpotterStream) throws -> KeywordResult? {
        guard let data = stream.resultJSON() else {
            throw KeywordCascadeError(message: "Rust KWS returned no keyword result.")
        }
        guard let object = try JSONSerialization.jsonObject(with: data) as? NSDictionary,
              var keyword = object["keyword"] as? String else { return nil }
        keyword = keyword.trimmingCharacters(in: .whitespacesAndNewlines)
        if keyword.hasPrefix("@") { keyword = String(keyword.dropFirst()) }
        if keyword.isEmpty { return nil }
        var timestamps: [Float] = []
        if let raw = object["timestamps"] as? NSArray {
            timestamps.reserveCapacity(raw.count)
            for value in raw {
                if let number = value as? NSNumber {
                    timestamps.append(number.floatValue)
                } else if let text = value as? NSString {
                    timestamps.append(text.floatValue)
                }
            }
        }
        guard let start = timestamps.first, let end = timestamps.last,
              start.isFinite, end.isFinite, start >= 0, end >= start,
              end - start <= configuration.maxKeywordSpanSeconds else {
            throw KeywordCascadeError(message: "Rust KWS rejected a non-contiguous keyword path.")
        }
        return KeywordResult(keyword: keyword, timestamps: timestamps)
    }

    private func appendRing(_ samples: [Float]) {
        ring.append(contentsOf: samples)
        if ring.count > ringCapacity {
            let remove = ring.count - ringCapacity
            ring.removeFirst(remove)
            ringStart += remove
        }
    }

    private func armConfirmation() throws {
        confirmStream = nil
        guard let stream = makeConfirmStream() else {
            throw KeywordCascadeError(message: "Could not create Rust confirmation stream.")
        }
        confirmStream = stream
        confirmOrigin = max(ringStart, candidateStart > configuration.confirmContext
                                           ? candidateStart - configuration.confirmContext : 0)
        let offset = min(confirmOrigin - ringStart, ring.count)
        confirmPending = Array(ring[offset...])
        confirmAccepted = confirmOrigin
        confirmNextDecode = confirmOrigin + configuration.decodeStep
    }

    private func consumeCascade(_ samples: [Float]) throws -> KeywordResult? {
        let count = samples.count
        if latched || count == 0 { return nil }
        appendRing(samples)
        liveTotal += count
        wakePending.append(contentsOf: samples)
        let wake = try acceptBounded(wakeStream, pending: &wakePending,
                                     accepted: &wakeAccepted, nextDecode: &wakeNextDecode)
        if let wake, wake.keyword == configuration.wakeKeyword {
            let startSeconds = wake.timestamps.first ?? 0
            let endSeconds = wake.timestamps.last ?? startSeconds
            let start = Int(max(0, startSeconds) * Float(configuration.sampleRate))
            let end = Int(max(startSeconds, endSeconds) * Float(configuration.sampleRate))
                + configuration.sampleRate / 20
            let overlaps = hasCandidate && candidateStart <= end && start <= candidateEnd
            if !overlaps {
                candidateStart = start
                candidateEnd = max(start, end)
                hasCandidate = true
                try armConfirmation()
            }
        }

        guard hasCandidate, confirmStream != nil else { return nil }
        if confirmAccepted + confirmPending.count < liveTotal {
            let alreadyCovered = confirmAccepted + confirmPending.count
            let newStart = max(alreadyCovered, liveTotal - count)
            let inputOffset = newStart - (liveTotal - count)
            confirmPending.append(contentsOf: samples[inputOffset..<count])
        }
        let command = try acceptBounded(confirmStream, pending: &confirmPending,
                                        accepted: &confirmAccepted, nextDecode: &confirmNextDecode)
        if let command, configuration.commandKeywords.contains(command.keyword) {
            latched = true
            return command
        }
        if liveTotal > candidateEnd + configuration.confirmTimeout {
            confirmStream = nil
            confirmPending.removeAll()
            hasCandidate = false
        }
        return nil
    }
}
#endif
