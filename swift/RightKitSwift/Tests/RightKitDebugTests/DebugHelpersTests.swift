import Foundation
import RightKitStore
import Testing
@testable import RightKitDebug

private enum SampleAction: String, Equatable {
    case start
    case stop
}

private enum SamplePhase: String, Equatable {
    case idle
    case recording
    case transcribing
}

private struct SampleError: LocalizedError {
    var errorDescription: String? { "boom" }
}

@Suite struct DebugHelpersTests {
    @Test func debugLaunchIsSetReturnsFalseForAbsentFlag() {
        #expect(!DebugLaunch.isSet("--rightkit-never-passed-flag-\(UUID().uuidString)"))
    }

    #if DEBUG
    @Test func forcedStepPrefersSeparateArgThenJoinedThenEnvThenZero() {
        let separate = LaunchArguments(["app", "--step", "3"])
        #expect(DebugLaunch.forcedStep(flag: "--step", environmentKey: "STEP", arguments: separate, environment: ["STEP": "9"]) == 3)

        let joined = LaunchArguments(["app", "--step=4"])
        #expect(DebugLaunch.forcedStep(flag: "--step", environmentKey: "STEP", arguments: joined, environment: ["STEP": "9"]) == 4)

        let envOnly = LaunchArguments(["app"])
        #expect(DebugLaunch.forcedStep(flag: "--step", environmentKey: "STEP", arguments: envOnly, environment: ["STEP": "7"]) == 7)

        let flagWithoutNumber = LaunchArguments(["app", "--step"])
        #expect(DebugLaunch.forcedStep(flag: "--step", environmentKey: "STEP", arguments: flagWithoutNumber, environment: [:]) == 0)

        let envNonNumber = LaunchArguments(["app"])
        #expect(DebugLaunch.forcedStep(flag: "--step", environmentKey: "STEP", arguments: envNonNumber, environment: ["STEP": "abc"]) == 0)

        #expect(DebugLaunch.forcedStep(flag: "--step", environmentKey: "STEP", arguments: LaunchArguments(["app"]), environment: [:]) == nil)
    }

    @Test func queueActionDispatchesKnownRawValueAndDiscardsMissingOrUnknown() {
        var queued: [SampleAction] = []
        var discarded = 0

        DebugSeeding.queueAction(
            flag: "--action",
            arguments: LaunchArguments(["app", "--action", "start"]),
            queue: { queued.append($0) },
            discard: { discarded += 1 }
        )
        #expect(queued == [.start])
        #expect(discarded == 0)

        DebugSeeding.queueAction(
            flag: "--action",
            arguments: LaunchArguments(["app", "--action=unknown"]),
            queue: { (a: SampleAction) in queued.append(a) },
            discard: { discarded += 1 }
        )
        #expect(queued == [.start])
        #expect(discarded == 1)

        DebugSeeding.queueAction(
            flag: "--action",
            arguments: LaunchArguments(["app"]),
            queue: { (a: SampleAction) in queued.append(a) },
            discard: { discarded += 1 }
        )
        #expect(discarded == 2)
    }

    @Test func recordingPreviewParsesDesignArgumentsAndMutesNonRecordingPhases() {
        let now = Date(timeIntervalSince1970: 1_700_000_100)
        let recordingArgs = LaunchArguments([
            "app",
            "--design-phase", "recording",
            "--design-status", "Listening",
            "--design-elapsed", "12.5",
            "--design-preview", "hello world",
        ])
        let recordingFixture: DebugRecordingPreview.Fixture<SamplePhase>? = DebugRecordingPreview.state(
            since: now,
            recording: SamplePhase.recording,
            level: 0.75,
            elapsed: 5,
            described: { $0 },
            presets: [],
            otherwise: nil,
            arguments: recordingArgs
        )
        #expect(recordingFixture?.phase == .recording)
        #expect(recordingFixture?.status == "Listening")
        #expect(recordingFixture?.startedAt == now.addingTimeInterval(-12.5))
        #expect(recordingFixture?.micLevel == 0.75)
        #expect(recordingFixture?.transcriptPreview == "hello world")

        let transcribingArgs = LaunchArguments(["app", "--design-phase=transcribing"])
        let transcribingFixture: DebugRecordingPreview.Fixture<SamplePhase>? = DebugRecordingPreview.state(
            since: now,
            recording: SamplePhase.recording,
            level: 0.75,
            elapsed: 8,
            described: { $0 },
            presets: [],
            otherwise: nil,
            arguments: transcribingArgs
        )
        #expect(transcribingFixture?.phase == .transcribing)
        #expect(transcribingFixture?.micLevel == 0)
        #expect(transcribingFixture?.startedAt == now.addingTimeInterval(-8))

        let fallback: String = DebugRecordingPreview.state(
            since: now,
            recording: SamplePhase.recording,
            level: 0.5,
            elapsed: 5,
            described: { _ in "described" },
            presets: [(flag: "--never-set-\(UUID().uuidString)", state: "preset")],
            otherwise: "default",
            arguments: LaunchArguments(["app"])
        )
        #expect(fallback == "default")

        #expect(DebugRecordingPreview.isStale(true, fixture: nil))
        #expect(DebugRecordingPreview.isStale(false, fixture: true))
        #expect(!DebugRecordingPreview.isStale(false, fixture: false))
        #expect(!DebugRecordingPreview.isStale(false, fixture: nil))
    }

    @MainActor
    @Test func debugRunRecordsSummarizeAndReportOutcomes() async {
        let run = DebugRun(starting: "boot")
        #expect(run.lines == ["boot"])
        #expect(run.latest == "boot")
        #expect(!run.didFail)

        await run.summarize { "3 passed" }
        #expect(run.latest == "done: 3 passed")
        #expect(!run.didFail)

        let reportURL = URL(fileURLWithPath: "/tmp/report.json")
        await run.report { emit in
            emit("step 1")
            return reportURL
        }
        #expect(run.reportPath == "/tmp/report.json")
        #expect(run.lines.contains("done"))
        #expect(!run.didFail)

        await run.summarize { throw SampleError() }
        #expect(run.didFail)
        #expect(run.latest == "error: boom")
    }
    #endif
}
