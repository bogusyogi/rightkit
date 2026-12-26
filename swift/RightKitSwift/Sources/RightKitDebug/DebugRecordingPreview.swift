#if DEBUG
import Foundation
import RightKitStore

/// The recording surface a design launch asks a gallery to show.
public enum DebugRecordingPreview {
    /// What `--design-phase` and its companion arguments describe.
    public struct Fixture<Phase> {
        public let phase: Phase
        public let status: String
        public let startedAt: Date
        public let micLevel: Double
        public let transcriptPreview: String?
    }

    /// The state described by `--design-phase` (with `--design-status`, `--design-elapsed` in seconds
    /// before `date`, and `--design-preview`), else the first preset whose flag is set, else `otherwise`.
    /// The `recording` phase is shown at `level`; every other phase is silent.
    public static func state<Phase: RawRepresentable & Equatable, State>(
        since date: Date,
        recording: Phase,
        level: Double,
        elapsed: Double,
        described: (Fixture<Phase>) -> State,
        presets: [(flag: String, state: State)],
        otherwise: State,
        arguments: LaunchArguments = LaunchArguments()
    ) -> State where Phase.RawValue == String {
        if let name = arguments.value(for: "--design-phase"), let phase = Phase(rawValue: name) {
            let seconds = arguments.value(for: "--design-elapsed").flatMap(Double.init) ?? elapsed
            return described(Fixture(
                phase: phase,
                status: arguments.value(for: "--design-status") ?? "",
                startedAt: date.addingTimeInterval(-seconds),
                micLevel: phase == recording ? level : 0,
                transcriptPreview: arguments.value(for: "--design-preview")))
        }
        return presets.first { DebugLaunch.isSet($0.flag) }?.state ?? otherwise
    }

    /// The system's staleness, or the one a design fixture forces.
    public static func isStale(_ system: Bool, fixture: Bool?) -> Bool {
        system || fixture == true
    }
}
#endif
