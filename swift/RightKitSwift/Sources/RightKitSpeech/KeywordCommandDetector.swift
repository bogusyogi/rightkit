#if !os(watchOS) // RightKitSpeech is iOS/macOS; the watch recorder is RightKitAudio
import Foundation

/// The host's spotter. Created and called only on the detector's queue.
public protocol KeywordSpotting: AnyObject {
    func reset()
    func consume(_ samples: [Float]) -> KeywordCascadeHit?
}

public struct DetectedKeywordCommand<CommandKind>: Sendable, Equatable
where CommandKind: RawRepresentable & Equatable & Sendable, CommandKind.RawValue == String {
    public typealias Kind = CommandKind

    public let kind: CommandKind
    public let wakeStartSample: Int

    public init(kind: CommandKind, wakeStartSample: Int) {
        self.kind = kind
        self.wakeStartSample = wakeStartSample
    }
}

/// Feeds captured audio to a spotter off the audio thread and reports the first command of a session.
public final class KeywordCommandDetector<CommandKind>: @unchecked Sendable
where CommandKind: RawRepresentable & Equatable & Sendable, CommandKind.RawValue == String {
    public typealias Command = DetectedKeywordCommand<CommandKind>

    private let queue: DispatchQueue
    private let runtimeName: String
    private let makeSpotter: @Sendable () throws -> any KeywordSpotting
    private let record: @Sendable (String, [String: Any]) -> Void
    private var spotter: (any KeywordSpotting)?
    private var handler: (@Sendable (Command) -> Void)?
    private var active = false

    public init(
        queueLabel: String,
        runtimeName: String,
        makeSpotter: @escaping @Sendable () throws -> any KeywordSpotting,
        record: @escaping @Sendable (String, [String: Any]) -> Void
    ) {
        queue = DispatchQueue(label: queueLabel, qos: .userInitiated)
        self.runtimeName = runtimeName
        self.makeSpotter = makeSpotter
        self.record = record
    }

    /// The model directory: `root/subdirectory` when it holds `markerFile`, otherwise `root`.
    public static func modelDirectory(in root: URL, subdirectory: String, markerFile: String) -> URL {
        let nested = root.appendingPathComponent(subdirectory, isDirectory: true)
        let marker = nested.appendingPathComponent(markerFile)
        return FileManager.default.fileExists(atPath: marker.path) ? nested : root
    }

    /// A detector whose model files ship in `bundle`: under `modelSubdirectory` when that holds
    /// `markerFile`, otherwise at the resource root.
    public convenience init(
        queueLabel: String,
        runtimeName: String,
        bundle: Bundle = .main,
        modelSubdirectory: String,
        markerFile: String,
        missingResources: any Error,
        makeSpotter: @escaping @Sendable (_ modelDirectory: String) throws -> any KeywordSpotting,
        record: @escaping @Sendable (String, [String: Any]) -> Void
    ) {
        let resourceRoot = bundle.resourceURL
        self.init(
            queueLabel: queueLabel,
            runtimeName: runtimeName,
            makeSpotter: {
                guard let resourceRoot else { throw missingResources }
                let directory = Self.modelDirectory(
                    in: resourceRoot, subdirectory: modelSubdirectory, markerFile: markerFile)
                return try makeSpotter(directory.path)
            },
            record: record)
    }

    public func start(handler: @escaping @Sendable (Command) -> Void) {
        queue.async { [weak self] in
            guard let self else { return }
            self.handler = handler
            self.active = true
            do {
                if let spotter = self.spotter {
                    spotter.reset()
                } else {
                    self.spotter = try self.makeSpotter()
                }
                self.record("kws_started", ["runtime": self.runtimeName])
            } catch {
                self.active = false
                self.record("kws_start_failed", ["error": error.localizedDescription])
            }
        }
    }

    public func consume(_ samples: [Float]) {
        guard !samples.isEmpty else { return }
        queue.async { [weak self] in
            guard let self, self.active, let spotter = self.spotter else { return }
            guard let result = spotter.consume(samples),
                  let kind = CommandKind(rawValue: result.command) else { return }
            self.active = false
            let command = Command(kind: kind, wakeStartSample: result.wakeStartSample)
            self.record("kws_command_confirmed", [
                "command": kind.rawValue,
                "wake_start_sample": command.wakeStartSample,
            ])
            self.handler?(command)
        }
    }

    public func stop() {
        queue.async { [weak self] in
            self?.active = false
            self?.handler = nil
            self?.spotter?.reset()
        }
    }
}
#endif
