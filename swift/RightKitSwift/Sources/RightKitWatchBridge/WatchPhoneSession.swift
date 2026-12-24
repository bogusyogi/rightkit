#if os(iOS) && canImport(WatchConnectivity)
import Foundation
import OSLog
import WatchConnectivity

/// What the host does with the events the iPhone's watch session reports. Callbacks run on the
/// WatchConnectivity delegate queue.
public struct WatchPhoneSessionHooks: Sendable {
    public var trace: @Sendable (String, [String: Any]) -> Void
    public var sessionChanged: @Sendable () -> Void
    public var wakeHint: @Sendable (String) -> Void
    public var pendingPurged: @Sendable ([String]) -> Void
    public var pendingContext: @Sendable ([String: Any]) -> Void
    /// Called before the received file is moved.
    public var fileArriving: @Sendable () -> Void
    public var recordingReceived: @Sendable () -> Void
    /// The payload pushed to the watch on activation.
    public var contextPayload: @Sendable () -> [String: Any]

    public init(
        trace: @escaping @Sendable (String, [String: Any]) -> Void,
        sessionChanged: @escaping @Sendable () -> Void,
        wakeHint: @escaping @Sendable (String) -> Void,
        pendingPurged: @escaping @Sendable ([String]) -> Void,
        pendingContext: @escaping @Sendable ([String: Any]) -> Void,
        fileArriving: @escaping @Sendable () -> Void,
        recordingReceived: @escaping @Sendable () -> Void,
        contextPayload: @escaping @Sendable () -> [String: Any]
    ) {
        self.trace = trace
        self.sessionChanged = sessionChanged
        self.wakeHint = wakeHint
        self.pendingPurged = pendingPurged
        self.pendingContext = pendingContext
        self.fileArriving = fileArriving
        self.recordingReceived = recordingReceived
        self.contextPayload = contextPayload
    }

    /// The usual iPhone hooks: a wake hint and an arriving file warm the transcriber, the pending list
    /// goes to `pendingStore`, a saved recording is announced & processed, and the Watch gets `modes`.
    public static func standard(
        trace: @escaping @Sendable (String, [String: Any]) -> Void,
        sessionChanged: Notification.Name,
        recordingReceived: Notification.Name,
        pendingStore: @escaping @MainActor @Sendable () -> WatchPendingStore,
        prefersReducedUsage: @escaping @Sendable () -> Bool,
        warm: @escaping @Sendable () async -> Void,
        process: @escaping @MainActor @Sendable () async -> Void,
        scheduleProcessing: @escaping @Sendable () -> Void,
        modes: @escaping @Sendable () -> [(id: String, name: String)]
    ) -> WatchPhoneSessionHooks {
        WatchPhoneSessionHooks(
            trace: trace,
            sessionChanged: { NotificationCenter.default.post(name: sessionChanged, object: nil) },
            wakeHint: WatchPrewarmPolicy.wakeHint(
                prefersReducedUsage: prefersReducedUsage,
                deferred: { trace("watch_wake_hint_prewarm_deferred", ["phase": $0]) },
                warm: warm
            ),
            pendingPurged: { ids in
                Task { @MainActor in pendingStore().applyPurged(ids) }
            },
            pendingContext: { applicationContext in
                nonisolated(unsafe) let context = applicationContext
                Task { @MainActor in pendingStore().apply(context: context) }
            },
            fileArriving: {
                Task.detached(priority: .userInitiated) { await warm() }
            },
            recordingReceived: {
                NotificationCenter.default.post(name: recordingReceived, object: nil)
                Task { @MainActor in await process() }
                scheduleProcessing()
            },
            contextPayload: {
                ["modes": modes().map { ["id": $0.id, "name": $0.name] }]
            }
        )
    }
}

public struct WatchPhoneSessionKeys: Sendable {
    public var wakeHint: String
    public var pendingPurged: String
    public var telemetryPayload: String
    public init(wakeHint: String, pendingPurged: String, telemetryPayload: String) {
        self.wakeHint = wakeHint
        self.pendingPurged = pendingPurged
        self.telemetryPayload = telemetryPayload
    }
}

/// The iPhone end of the watch link: the `WCSessionDelegate` that receives recordings, wake hints,
/// pending-list updates and relayed watch telemetry.
public final class WatchPhoneSession: NSObject, WCSessionDelegate, Sendable {
    private let inbox: @Sendable () -> WatchRecordingInbox
    private let keys: WatchPhoneSessionKeys
    private let hooks: WatchPhoneSessionHooks
    private let logger: Logger

    public init(keys: WatchPhoneSessionKeys, logSubsystem: String,
                inbox: @escaping @Sendable () -> WatchRecordingInbox, hooks: WatchPhoneSessionHooks) {
        self.keys = keys
        self.inbox = inbox
        self.hooks = hooks
        self.logger = Logger(subsystem: logSubsystem, category: "watch-inbox")
        super.init()
    }

    public func activate() {
        guard WCSession.isSupported() else { return }
        WCSession.default.delegate = self
        WCSession.default.activate()
        syncContextToWatch()
        hooks.trace("watch_session_activation_requested", [:])
    }

    public func session(
        _ session: WCSession,
        activationDidCompleteWith activationState: WCSessionActivationState,
        error: Error?
    ) {
        hooks.trace("watch_session_activation_completed", [
            "state": activationState.rawValue,
            "error": error?.localizedDescription ?? "none",
        ])
        hooks.sessionChanged()
        guard error == nil, activationState == .activated else { return }
        syncContextToWatch()
        try? inbox().resendDurableAcknowledgements(transport: WCSessionTransport(session: session))
    }

    public func sessionDidBecomeInactive(_ session: WCSession) {
        hooks.sessionChanged()
    }

    public func sessionDidDeactivate(_ session: WCSession) {
        session.activate()
        hooks.sessionChanged()
    }

    public func sessionReachabilityDidChange(_ session: WCSession) {
        hooks.trace("watch_session_reachability_changed", [
            "reachable": session.isReachable,
            "installed": session.isWatchAppInstalled,
        ])
        hooks.sessionChanged()
    }

    public func session(_ session: WCSession, didReceiveMessage message: [String: Any]) {
        handlePendingPurgeAck(message)
        guard let phase = message[keys.wakeHint] as? String else { return }
        hooks.trace("watch_wake_hint", ["phase": phase])
        hooks.wakeHint(phase)
    }

    public func session(
        _ session: WCSession,
        didReceiveMessage message: [String: Any],
        replyHandler: @escaping ([String: Any]) -> Void
    ) {
        handlePendingPurgeAck(message)
        replyHandler((try? inbox().receiptReply(to: message)) ?? [:])
    }

    public func session(_ session: WCSession, didReceiveApplicationContext applicationContext: [String: Any]) {
        hooks.pendingContext(applicationContext)
    }

    public func session(_ session: WCSession, didReceiveUserInfo userInfo: [String: Any] = [:]) {
        handlePendingPurgeAck(userInfo)
        guard let payload = userInfo[keys.telemetryPayload] as? [String: Any],
              let event = payload["event"] as? String else { return }
        var fields = payload
        fields.removeValue(forKey: "event")
        hooks.trace("watch_remote_\(event)", fields)
    }

    public func session(_ session: WCSession, didReceive file: WCSessionFile) {
        hooks.fileArriving()
        do {
            let receivedID = try inbox().receive(
                fileURL: file.fileURL,
                metadata: file.metadata ?? [:],
                transport: WCSessionTransport(session: session)
            )
            hooks.recordingReceived()
            hooks.trace("watch_recording_received", [
                "recording_id": receivedID,
                "bytes": file.metadata?["byteCount"] as? Int64 ?? 0,
            ])
        } catch {
            let recordingID = (file.metadata?["id"] as? String) ?? "unknown"
            hooks.trace("watch_recording_receipt_failed", [
                "recording_id": recordingID,
                "error": error.localizedDescription,
            ])
            logger.error("Watch recording receipt failed: \(error.localizedDescription, privacy: .public)")
        }
    }

    private func handlePendingPurgeAck(_ payload: [String: Any]) {
        guard let ids = payload[keys.pendingPurged] as? [String] else { return }
        hooks.trace("watch_pending_purge_acked", ["count": ids.count])
        hooks.pendingPurged(ids)
    }

    private func syncContextToWatch() {
        guard WCSession.isSupported() else { return }
        let payload = hooks.contextPayload()
        try? WCSession.default.updateApplicationContext(payload)
        WCSessionTransport().transferUserInfo(payload)
    }
}
#endif
