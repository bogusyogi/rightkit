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

/// The `rightkit_asr_kws_*` C functions (`rightkit_asr_kws.h`) a host links, each passed straight
/// through. This module links no spotter.
public struct KeywordSpotterSymbols: Sendable {
    public typealias ErrorOut = UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>

    public var runtimeInit: @Sendable (UnsafePointer<CChar>?, ErrorOut?) -> Int32
    public var spotterCreate: @Sendable (
        UnsafePointer<CChar>?, UnsafePointer<CChar>?, Float, Int32, Int32, ErrorOut?) -> OpaquePointer?
    public var spotterDestroy: @Sendable (OpaquePointer?) -> Void
    public var streamCreate: @Sendable (OpaquePointer?) -> OpaquePointer?
    public var streamDestroy: @Sendable (OpaquePointer?) -> Void
    public var streamAccept: @Sendable (OpaquePointer?, UnsafePointer<Float>?, Int32) -> Int32
    public var streamIsReady: @Sendable (OpaquePointer?, OpaquePointer?) -> Int32
    public var streamDecode: @Sendable (OpaquePointer?, OpaquePointer?) -> Int32
    public var streamResultJSON: @Sendable (OpaquePointer?, OpaquePointer?) -> UnsafeMutablePointer<CChar>?
    public var stringFree: @Sendable (UnsafeMutablePointer<CChar>?) -> Void

    public init(
        runtimeInit: @escaping @Sendable (UnsafePointer<CChar>?, ErrorOut?) -> Int32,
        spotterCreate: @escaping @Sendable (
            UnsafePointer<CChar>?, UnsafePointer<CChar>?, Float, Int32, Int32, ErrorOut?) -> OpaquePointer?,
        spotterDestroy: @escaping @Sendable (OpaquePointer?) -> Void,
        streamCreate: @escaping @Sendable (OpaquePointer?) -> OpaquePointer?,
        streamDestroy: @escaping @Sendable (OpaquePointer?) -> Void,
        streamAccept: @escaping @Sendable (OpaquePointer?, UnsafePointer<Float>?, Int32) -> Int32,
        streamIsReady: @escaping @Sendable (OpaquePointer?, OpaquePointer?) -> Int32,
        streamDecode: @escaping @Sendable (OpaquePointer?, OpaquePointer?) -> Int32,
        streamResultJSON: @escaping @Sendable (OpaquePointer?, OpaquePointer?) -> UnsafeMutablePointer<CChar>?,
        stringFree: @escaping @Sendable (UnsafeMutablePointer<CChar>?) -> Void
    ) {
        self.runtimeInit = runtimeInit
        self.spotterCreate = spotterCreate
        self.spotterDestroy = spotterDestroy
        self.streamCreate = streamCreate
        self.streamDestroy = streamDestroy
        self.streamAccept = streamAccept
        self.streamIsReady = streamIsReady
        self.streamDecode = streamDecode
        self.streamResultJSON = streamResultJSON
        self.stringFree = stringFree
    }

    /// Copies an error message out of the library and releases it.
    fileprivate func takeMessage(_ error: UnsafeMutablePointer<CChar>?) -> String {
        guard let error else { return "unknown error" }
        defer { stringFree(error) }
        return String(cString: error)
    }
}

/// The decoder settings every spotter is created with.
public struct KeywordSpotterTuning: Sendable, Equatable {
    public var keywordThreshold: Float = 0.25
    public var maxActivePaths: Int32 = 8
    public var activePathTtlFrames: Int32 = 38

    public init() {}
}

extension KeywordSpotterLibrary {
    public init(symbols: KeywordSpotterSymbols, tuning: KeywordSpotterTuning = KeywordSpotterTuning()) {
        self.init(
            createSpotter: { modelDirectory, keywordsFile in
                var error: UnsafeMutablePointer<CChar>?
                guard let handle = symbols.spotterCreate(
                    modelDirectory, keywordsFile, tuning.keywordThreshold,
                    tuning.maxActivePaths, tuning.activePathTtlFrames, &error
                ) else {
                    throw KeywordCascadeError(
                        message: "Could not load \(keywordsFile): \(symbols.takeMessage(error))")
                }
                return handle
            },
            destroySpotter: { symbols.spotterDestroy($0) },
            createStream: { symbols.streamCreate($0) },
            destroyStream: { symbols.streamDestroy($0) },
            accept: { symbols.streamAccept($0, $1, $2) == 0 },
            readiness: { symbols.streamIsReady($0, $1) },
            decode: { symbols.streamDecode($0, $1) == 0 },
            resultJSON: { spotter, stream in
                guard let json = symbols.streamResultJSON(spotter, stream) else { return nil }
                let data = Data(bytes: json, count: strlen(json))
                symbols.stringFree(json)
                return data
            }
        )
    }
}

extension LibraryKeywordSpotting {
    /// Binds ONNX Runtime, then loads the wake and confirm spotters from `modelDirectory`.
    public convenience init(
        symbols: KeywordSpotterSymbols,
        modelDirectory: String,
        wakeKeywordsFile: String,
        confirmKeywordsFile: String,
        configuration: KeywordCascadeConfiguration,
        tuning: KeywordSpotterTuning = KeywordSpotterTuning()
    ) throws {
        var error: UnsafeMutablePointer<CChar>?
        guard symbols.runtimeInit(nil, &error) == 0 else {
            throw KeywordCascadeError(message: "Could not bind ONNX Runtime: \(symbols.takeMessage(error))")
        }
        try self.init(
            library: KeywordSpotterLibrary(symbols: symbols, tuning: tuning),
            modelDirectory: modelDirectory,
            wakeKeywordsFile: wakeKeywordsFile,
            confirmKeywordsFile: confirmKeywordsFile,
            configuration: configuration)
    }
}
#endif
