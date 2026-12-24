import Foundation

public struct MicrophoneTestCopy: Sendable {
    public var permissionRequired: String
    public var permissionDenied: String
    public var running: String
    public var stopped: String
    public var failed: @Sendable (String) -> String

    public init(permissionRequired: String, permissionDenied: String, running: String,
                stopped: String, failed: @escaping @Sendable (String) -> String) {
        self.permissionRequired = permissionRequired
        self.permissionDenied = permissionDenied
        self.running = running
        self.stopped = stopped
        self.failed = failed
    }
}

/// The screen state and recorder a microphone test drives.
@MainActor
public protocol MicrophoneTestHost: AnyObject {
    var isMicTesting: Bool { get set }
    var status: String { get set }
    var latestAudioURL: URL? { get set }
    var micLevel: Double { get set }
    func requestMicrophonePermission() async -> Bool
    func startTestRecording() throws -> URL
    func stopTestRecording()
    func testFailureReason(_ error: Error) -> String
    func clearRecordingActiveFlag()
    func startMicTestMetering()
    func stopMetering()
    func showTestWarning(_ message: String)
    func removeCapturedAudio(at url: URL)
}

@MainActor
public enum MicrophoneTestFlow {
    public static func start<H: MicrophoneTestHost>(_ host: H, copy: MicrophoneTestCopy) async {
        guard await host.requestMicrophonePermission() else {
            host.status = copy.permissionRequired
            host.showTestWarning(copy.permissionDenied)
            return
        }
        do {
            host.latestAudioURL = try host.startTestRecording()
            host.isMicTesting = true
            host.clearRecordingActiveFlag()
            host.status = copy.running
            host.startMicTestMetering()
        } catch {
            host.status = copy.failed(host.testFailureReason(error))
            host.showTestWarning(host.status)
        }
    }

    /// The test button: stops the test that is running, otherwise starts one.
    public static func toggle<H: MicrophoneTestHost>(_ host: H, copy: MicrophoneTestCopy) async {
        if host.isMicTesting {
            stop(host, copy: copy)
        } else {
            await start(host, copy: copy)
        }
    }

    /// The test file is throwaway: it is removed once the recorder has closed it.
    public static func stop<H: MicrophoneTestHost>(_ host: H, copy: MicrophoneTestCopy) {
        guard host.isMicTesting else { return }
        let audioURL = host.latestAudioURL
        host.stopTestRecording()
        host.stopMetering()
        host.isMicTesting = false
        host.micLevel = 0
        host.status = copy.stopped
        if let audioURL {
            host.removeCapturedAudio(at: audioURL)
        }
    }
}
