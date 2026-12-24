import Foundation

/// The shareable support report: versions, states and counts. It has no field for transcript text, audio
/// paths, model URLs or user text rules, and every free-form string passes through `PrivacyRedactor`.
public struct SupportDiagnosticsReport: Codable, Equatable, Sendable {
    public struct App: Codable, Equatable, Sendable {
        public var version: String
        public var build: String
        public var bundleIdentifier: String
        public var appGroup: String
    }

    public struct Runtime: Codable, Equatable, Sendable {
        public var generatedAt: Date
        public var osVersion: String
        public var processEnvironment: String
    }

    public struct Model: Codable, Equatable, Sendable {
        public var identifier: String
        public var phase: String
        public var progressPercent: Int

        public init(identifier: String, phase: String, progressPercent: Int) {
            self.identifier = identifier
            self.phase = phase
            self.progressPercent = progressPercent
        }
    }

    public struct Recording: Codable, Equatable, Sendable {
        public var state: String
        public var hasCapturedAudio: Bool
        public var latestTranscriptCharacterCount: Int
        public var recentTranscriptCount: Int

        public init(
            state: String,
            hasCapturedAudio: Bool,
            latestTranscriptCharacterCount: Int,
            recentTranscriptCount: Int
        ) {
            self.state = state
            self.hasCapturedAudio = hasCapturedAudio
            self.latestTranscriptCharacterCount = latestTranscriptCharacterCount
            self.recentTranscriptCount = recentTranscriptCount
        }
    }

    public struct TextRules: Codable, Equatable, Sendable {
        public var vocabularyCount: Int
        public var snippetCount: Int

        public init(vocabularyCount: Int, snippetCount: Int) {
            self.vocabularyCount = vocabularyCount
            self.snippetCount = snippetCount
        }
    }

    public struct Privacy: Codable, Equatable, Sendable {
        public var transcriptTextIncluded: Bool
        public var audioPathIncluded: Bool
        public var modelURLIncluded: Bool
        public var userTextRulesIncluded: Bool
        public var clipboardLocalOnlyExpirySeconds: Int
    }

    public struct Controls: Codable, Equatable, Sendable {
        public var appShortcuts: [String]
        public var backTapViaShortcuts: Bool
        public var actionButtonViaShortcuts: Bool
        public var liveActivitiesConfigured: Bool
    }

    public var app: App
    public var runtime: Runtime
    public var model: Model
    public var recording: Recording
    public var textRules: TextRules
    public var selectedPolishMode: String
    public var privacy: Privacy
    public var controls: Controls

    public static func make(
        generatedAt: Date = Date(),
        appVersion: String,
        build: String,
        bundleIdentifier: String,
        appGroup: String,
        osVersion: String = ProcessInfo.processInfo.operatingSystemVersionString,
        processEnvironment: String = SupportDiagnosticsReport.runtimeEnvironment,
        model: Model,
        recording: Recording,
        textRules: TextRules,
        selectedPolishMode: String,
        clipboardLocalOnlyExpirySeconds: Int,
        appShortcuts: [String],
        backTapViaShortcuts: Bool,
        actionButtonViaShortcuts: Bool,
        liveActivitiesConfigured: Bool
    ) -> SupportDiagnosticsReport {
        SupportDiagnosticsReport(
            app: App(
                version: safe(appVersion),
                build: safe(build),
                bundleIdentifier: safe(bundleIdentifier),
                appGroup: appGroup
            ),
            runtime: Runtime(
                generatedAt: generatedAt,
                osVersion: safe(osVersion),
                processEnvironment: safe(processEnvironment)
            ),
            model: Model(
                identifier: safe(model.identifier),
                phase: safe(model.phase),
                progressPercent: min(max(model.progressPercent, 0), 100)
            ),
            recording: Recording(
                state: safe(recording.state),
                hasCapturedAudio: recording.hasCapturedAudio,
                latestTranscriptCharacterCount: max(recording.latestTranscriptCharacterCount, 0),
                recentTranscriptCount: max(recording.recentTranscriptCount, 0)
            ),
            textRules: TextRules(
                vocabularyCount: max(textRules.vocabularyCount, 0),
                snippetCount: max(textRules.snippetCount, 0)
            ),
            selectedPolishMode: safe(selectedPolishMode),
            privacy: Privacy(
                transcriptTextIncluded: false,
                audioPathIncluded: false,
                modelURLIncluded: false,
                userTextRulesIncluded: false,
                clipboardLocalOnlyExpirySeconds: clipboardLocalOnlyExpirySeconds
            ),
            controls: Controls(
                appShortcuts: appShortcuts,
                backTapViaShortcuts: backTapViaShortcuts,
                actionButtonViaShortcuts: actionButtonViaShortcuts,
                liveActivitiesConfigured: liveActivitiesConfigured
            )
        )
    }

    public func jsonString() -> String {
        let encoder = JSONEncoder()
        encoder.dateEncodingStrategy = .iso8601
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
        guard let data = try? encoder.encode(self),
              let string = String(data: data, encoding: .utf8) else {
            return "{}"
        }
        return string
    }

    /// Marketing version and build number from the bundle; the build falls back to `fallbackBuild`, else to the version.
    public static func appVersionLine(
        from bundle: Bundle = .main,
        fallbackVersion: String,
        fallbackBuild: String? = nil
    ) -> (version: String, build: String) {
        let info = bundle.infoDictionary
        let version = info?["CFBundleShortVersionString"] as? String ?? fallbackVersion
        let build = info?["CFBundleVersion"] as? String ?? fallbackBuild ?? version
        return (version, build)
    }

    public static func recordingState(isRecording: Bool, isTranscribing: Bool, isMicTesting: Bool) -> String {
        if isRecording { return "recording" }
        if isTranscribing { return "transcribing" }
        if isMicTesting { return "mic-testing" }
        return "idle"
    }

    public static var runtimeEnvironment: String {
        #if targetEnvironment(simulator)
        return "simulator"
        #else
        return "device"
        #endif
    }

    private static func safe(_ value: String) -> String {
        PrivacyRedactor().redact(value)
    }
}
