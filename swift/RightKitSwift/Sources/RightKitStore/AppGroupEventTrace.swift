public extension AppGroupEvent {
    /// The name and fields the event is logged under.
    var traceRecord: (name: String, fields: [String: Any]) {
        switch self {
        case let .lockOpenFallback(errno):
            ("app_group_lock_open_fallback", ["errno": Int(errno)])
        case let .lockAcquireFailed(reason, errno, waitedMilliseconds):
            ("app_group_lock_acquire_failed", ["reason": reason, "errno": Int(errno), "waited_ms": waitedMilliseconds])
        case let .lockTimeout(waitedMilliseconds):
            ("app_group_lock_timeout", ["waited_ms": waitedMilliseconds])
        case let .commandSubmitFailed(requestID):
            ("dictation_command_submit_failed", ["request_id": requestID.uuidString])
        case let .commandAcknowledgeFailed(requestIDs):
            ("dictation_command_acknowledge_failed", ["request_ids": requestIDs.map(\.uuidString).joined(separator: ",")])
        case let .persistenceFailed(key):
            ("app_group_persistence_failed", ["key": key])
        }
    }
}
