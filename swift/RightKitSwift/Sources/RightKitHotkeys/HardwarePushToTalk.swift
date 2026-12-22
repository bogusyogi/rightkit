import Foundation

/// The recorder that hardware input drives. `captureSessionID` identifies one recording so that
/// release & abort only end a recording this input started.
@MainActor
public protocol HardwareRecordingHost: AnyObject {
    var isCaptureRecording: Bool { get }
    var isCaptureTranscribing: Bool { get }
    var captureSessionID: String? { get }
    func startCapture() async
    func stopCapture() async
    func cancelCapture() async
    func toggleCapture() async
}

/// Hold-to-record over one or more physical keys: arm delay, release, chord abort & ownership.
@MainActor
public final class PushToTalkHoldController {
    private enum PendingEnd { case stop, cancel }

    public weak var host: (any HardwareRecordingHost)?
    public var isEnabled = true
    public var isSceneActive = false

    private let armDelayMilliseconds: Int
    private let chordAbortWindowMilliseconds: Int
    private var armTask: Task<Void, Never>?
    public private(set) var generation = UUID()
    private var selectedKeysHeld = Set<Int>()
    private var holdStartedAt: ContinuousClock.Instant?
    public private(set) var ownsSession = false
    private var ownedSessionID: String?
    private var startInFlight = false
    private var pendingEnd: PendingEnd?
    private var stopIssued = false
    private var keySelectionEpoch = 0

    public init(armDelayMilliseconds: Int = 180, chordAbortWindowMilliseconds: Int = 1_000) {
        self.armDelayMilliseconds = armDelayMilliseconds
        self.chordAbortWindowMilliseconds = chordAbortWindowMilliseconds
    }

    /// The configured key changed. `inputAvailable` is consulted only for a press.
    public func selectedKeyChanged(_ key: Int, pressed: Bool, inputAvailable: () -> Bool) {
        if pressed {
            guard isSceneActive, isEnabled, inputAvailable() else { return }
            beginHold(key)
        } else {
            endHold(key)
        }
    }

    /// Another key went down; shortly after the hold began this is a chord, not dictation.
    public func otherKeyPressed(inputAvailable: () -> Bool) {
        guard isSceneActive, isEnabled else { return }
        guard inputAvailable() else { return }
        guard !selectedKeysHeld.isEmpty,
              let started = holdStartedAt,
              started.duration(to: ContinuousClock().now) < .milliseconds(chordAbortWindowMilliseconds) else { return }
        abortArmingForChord()
    }

    private func beginHold(_ key: Int) {
        let wasEmpty = selectedKeysHeld.isEmpty
        if !wasEmpty {
            selectedKeysHeld.insert(key)
            return
        }
        guard host?.isCaptureRecording != true, host?.isCaptureTranscribing != true else { return }
        selectedKeysHeld.insert(key)
        holdStartedAt = ContinuousClock().now
        stopIssued = false
        pendingEnd = nil
        let token = UUID()
        generation = token
        keySelectionEpoch += 1
        let holdKeyEpoch = keySelectionEpoch
        armTask?.cancel()
        let delay = armDelayMilliseconds
        armTask = Task { @MainActor [weak self] in
            try? await Task.sleep(for: .milliseconds(delay))
            guard let self, !Task.isCancelled, self.generation == token,
                  self.keySelectionEpoch == holdKeyEpoch,
                  self.isEnabled, !self.selectedKeysHeld.isEmpty,
                  self.host?.isCaptureRecording != true,
                  self.host?.isCaptureTranscribing != true else { return }
            self.startInFlight = true
            guard let host = self.host else { return }
            let previousSessionID = host.captureSessionID
            await host.startCapture()
            self.startInFlight = false
            let startedOurSession = host.isCaptureRecording
                && host.captureSessionID != nil
                && host.captureSessionID != previousSessionID
            guard !self.selectedKeysHeld.isEmpty, self.generation == token,
                  self.keySelectionEpoch == holdKeyEpoch else {
                guard startedOurSession else { return }
                if case .stop = self.pendingEnd {
                    await host.stopCapture()
                } else {
                    await host.cancelCapture()
                }
                return
            }
            guard startedOurSession, let sessionID = host.captureSessionID else { return }
            self.ownsSession = true
            self.ownedSessionID = sessionID
        }
    }

    private func endHold(_ key: Int) {
        guard !selectedKeysHeld.isEmpty else { return }
        selectedKeysHeld.remove(key)
        guard selectedKeysHeld.isEmpty else { return }
        holdStartedAt = nil
        if startInFlight {
            pendingEnd = .stop
            return
        }
        generation = UUID()
        armTask?.cancel()
        armTask = nil
        guard ownsSession, !stopIssued, let host else { return }
        stopIssued = true
        ownsSession = false
        let sessionID = ownedSessionID
        ownedSessionID = nil
        guard host.isCaptureRecording, host.captureSessionID == sessionID else { return }
        Task { @MainActor in await host.stopCapture() }
    }

    private func abortArmingForChord() {
        let cancelOwned = ownsSession
        if startInFlight { pendingEnd = .cancel }
        generation = UUID()
        armTask?.cancel()
        armTask = nil
        selectedKeysHeld.removeAll()
        holdStartedAt = nil
        if cancelOwned { cancelOwnedSession() }
    }

    public func cancelOwnedSession() {
        if startInFlight { pendingEnd = .cancel }
        generation = UUID()
        armTask?.cancel()
        armTask = nil
        selectedKeysHeld.removeAll()
        holdStartedAt = nil
        guard ownsSession, !stopIssued, let host else {
            startInFlight = false
            return
        }
        stopIssued = true
        ownsSession = false
        startInFlight = false
        let sessionID = ownedSessionID
        ownedSessionID = nil
        guard host.isCaptureRecording, host.captureSessionID == sessionID else { return }
        Task { @MainActor in await host.cancelCapture() }
    }

    /// The setting or key selection changed.
    public func invalidateInputState(cancelOwned: Bool) {
        keySelectionEpoch += 1
        generation = UUID()
        armTask?.cancel()
        armTask = nil
        selectedKeysHeld.removeAll()
        holdStartedAt = nil
        pendingEnd = cancelOwned ? .cancel : nil
        if cancelOwned { cancelOwnedSession() }
    }

    public func stopArming() {
        armTask?.cancel()
        armTask = nil
    }
}
