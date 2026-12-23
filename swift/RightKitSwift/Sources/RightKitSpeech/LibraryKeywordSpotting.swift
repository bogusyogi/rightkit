#if !os(watchOS) // RightKitSpeech is iOS/macOS; the watch recorder is RightKitAudio
import Foundation

/// A keyword-spotter library the host links, as the calls this module makes on it. The closures hold
/// the host's model settings; this module links no spotter.
public struct KeywordSpotterLibrary: Sendable {
    public var createSpotter: @Sendable (_ modelDirectory: String, _ keywordsFile: String) throws -> OpaquePointer
    public var destroySpotter: @Sendable (_ spotter: OpaquePointer) -> Void
    public var createStream: @Sendable (_ spotter: OpaquePointer) -> OpaquePointer?
    public var destroyStream: @Sendable (_ stream: OpaquePointer) -> Void
    /// False when the stream rejects the samples.
    public var accept: @Sendable (_ stream: OpaquePointer, _ samples: UnsafePointer<Float>?, _ count: Int32) -> Bool
    /// 1 when a decode step is ready, 0 when not, negative on failure.
    public var readiness: @Sendable (_ spotter: OpaquePointer, _ stream: OpaquePointer) -> Int32
    public var decode: @Sendable (_ spotter: OpaquePointer, _ stream: OpaquePointer) -> Bool
    public var resultJSON: @Sendable (_ spotter: OpaquePointer, _ stream: OpaquePointer) -> Data?

    public init(
        createSpotter: @escaping @Sendable (String, String) throws -> OpaquePointer,
        destroySpotter: @escaping @Sendable (OpaquePointer) -> Void,
        createStream: @escaping @Sendable (OpaquePointer) -> OpaquePointer?,
        destroyStream: @escaping @Sendable (OpaquePointer) -> Void,
        accept: @escaping @Sendable (OpaquePointer, UnsafePointer<Float>?, Int32) -> Bool,
        readiness: @escaping @Sendable (OpaquePointer, OpaquePointer) -> Int32,
        decode: @escaping @Sendable (OpaquePointer, OpaquePointer) -> Bool,
        resultJSON: @escaping @Sendable (OpaquePointer, OpaquePointer) -> Data?
    ) {
        self.createSpotter = createSpotter
        self.destroySpotter = destroySpotter
        self.createStream = createStream
        self.destroyStream = destroyStream
        self.accept = accept
        self.readiness = readiness
        self.decode = decode
        self.resultJSON = resultJSON
    }
}

/// ``KeywordSpotting`` over a ``KeywordSpotterLibrary``: a wake spotter and a confirm spotter behind a
/// ``KeywordCascade``. Spotters outlive their streams and both are destroyed with their owners.
public final class LibraryKeywordSpotting: KeywordSpotting {
    private final class Spotter {
        let library: KeywordSpotterLibrary
        let handle: OpaquePointer

        init(_ library: KeywordSpotterLibrary, modelDirectory: String, keywordsFile: String) throws {
            self.library = library
            handle = try library.createSpotter(modelDirectory, keywordsFile)
        }

        deinit { library.destroySpotter(handle) }
    }

    private final class Stream: KeywordSpotterStream {
        let spotter: Spotter
        let handle: OpaquePointer

        init?(_ spotter: Spotter) {
            guard let handle = spotter.library.createStream(spotter.handle) else { return nil }
            self.handle = handle
            self.spotter = spotter
        }

        deinit { spotter.library.destroyStream(handle) }

        func accept(_ samples: UnsafePointer<Float>?, count: Int32) -> Bool {
            spotter.library.accept(handle, samples, count)
        }

        func readiness() -> Int32 { spotter.library.readiness(spotter.handle, handle) }

        func decode() -> Bool { spotter.library.decode(spotter.handle, handle) }

        func resultJSON() -> Data? { spotter.library.resultJSON(spotter.handle, handle) }
    }

    private let cascade: KeywordCascade

    public init(
        library: KeywordSpotterLibrary,
        modelDirectory: String,
        wakeKeywordsFile: String,
        confirmKeywordsFile: String,
        configuration: KeywordCascadeConfiguration
    ) throws {
        let wake = try Spotter(library, modelDirectory: modelDirectory, keywordsFile: wakeKeywordsFile)
        let confirm = try Spotter(library, modelDirectory: modelDirectory, keywordsFile: confirmKeywordsFile)
        cascade = try KeywordCascade(
            configuration: configuration,
            makeWakeStream: { Stream(wake) },
            makeConfirmStream: { Stream(confirm) })
    }

    public func reset() {
        cascade.reset()
    }

    public func consume(_ samples: [Float]) -> KeywordCascadeHit? {
        cascade.consume(samples)
    }
}
#endif
