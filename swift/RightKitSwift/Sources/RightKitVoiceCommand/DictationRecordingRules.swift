import Foundation
import RightKitStore

/// Why a recording was stopped, with the name it is logged under.
public enum DictationStopReason: Sendable, Equatable, CaseIterable {
    case manual
    case interruption
    case routeChanged
    case durationLimit
    case retry

    public var logName: String {
        switch self {
        case .manual: return "manual"
        case .interruption: return "interruption"
        case .routeChanged: return "route_changed"
        case .durationLimit: return "duration_limit"
        case .retry: return "retry"
        }
    }
}

extension DictationCapturePipeline {
    /// Ends a recording the system asked to end (interruption, route loss, limit). A stop or cancel
    /// already running is left alone, so audio being saved survives a second audio event. The
    /// recording is cancelled only when stopping it fails.
    public static func finishFromSystem<H: DictationCaptureHost>(_ host: H, source: String) async {
        guard host.finalizationTask == nil, !host.cancellationInProgress else { return }
        do {
            _ = try await stop(host, source: source)
        } catch {
            try? await cancel(host, source: source)
        }
    }
}

/// Recordings handed over by another device wait while this one is recording or transcribing.
public enum DictationDeferredWork {
    /// `process` runs only when idle and its status is returned; otherwise `queuedStatus` is.
    @MainActor
    public static func runWhenIdle(
        isRecording: Bool,
        isTranscribing: Bool,
        queuedStatus: String,
        process: @MainActor () async -> String
    ) async -> (status: String, ran: Bool) {
        guard !isRecording, !isTranscribing else { return (queuedStatus, false) }
        return (await process(), true)
    }
}

/// Clears state left by a recording process that died, when the app comes up.
public enum DictationLaunchRecovery {
    /// Does nothing while a recording is live anywhere. `snapshot` and `lease` are read by the
    /// caller before this runs, so clearing the flag cannot change the decision.
    public static func run(
        controlState: RecordingControlState,
        snapshot: DictationSnapshot?,
        lease: AppGroupOwnerLease?,
        leaseTTL: TimeInterval,
        isRecordingLocally: Bool,
        store: DictationStateStore,
        clearRecordingActive: () -> Void
    ) {
        guard !controlState.isActive else { return }
        clearRecordingActive()
        let leaseOwnsSnapshot = lease?.sessionID == snapshot?.sessionID
            && lease?.isLive(ttl: leaseTTL) == true
        store.resetIfStale(
            coordinatorIsWorking: isRecordingLocally,
            ownerLeaseIsLive: leaseOwnsSnapshot
        )
    }
}

public extension DictationLaunchRecovery {
    /// Reads the snapshot, the lease and the control state, in that order, then runs the recovery.
    @MainActor
    static func run(
        store: DictationStateStore,
        lease: () -> AppGroupOwnerLease?,
        controlState: () -> RecordingControlState,
        leaseTTL: TimeInterval,
        isRecordingLocally: () -> Bool,
        clearRecordingActive: () -> Void
    ) {
        let snapshot = store.snapshot
        let ownerLease = lease()
        let state = controlState()
        run(
            controlState: state,
            snapshot: snapshot,
            lease: ownerLease,
            leaseTTL: leaseTTL,
            isRecordingLocally: isRecordingLocally(),
            store: store,
            clearRecordingActive: clearRecordingActive
        )
    }
}

/// This process's side of the single recording lease shared with extensions.
public enum RecordingOwnership {
    /// `name#pid`, the handle a lease records.
    public static var processHandle: String {
        "\(ProcessInfo.processInfo.processName)#\(ProcessInfo.processInfo.processIdentifier)"
    }

    /// The owner of a lease that is still live.
    public static func liveOwner(of lease: AppGroupOwnerLease?, ttl: TimeInterval, now: Date = Date()) -> String? {
        guard let lease, lease.isLive(at: now, ttl: ttl) else { return nil }
        return lease.owner
    }

    public static func isOtherProcess(_ owner: String?, handle: String) -> Bool {
        guard let owner else { return false }
        return owner != handle
    }

    /// Claims the lease, turning the claim's failures into the host's errors.
    public static func claim(
        _ claim: RecordingOwnerClaim,
        sessionID: String?,
        heldByAnother: (_ owner: String) -> Error,
        unavailable: @autoclosure () -> Error
    ) throws {
        do {
            try claim.claim(sessionID: sessionID)
        } catch RecordingOwnerClaimError.heldByAnotherOwner(let owner) {
            throw heldByAnother(owner)
        } catch {
            throw unavailable()
        }
    }
}
