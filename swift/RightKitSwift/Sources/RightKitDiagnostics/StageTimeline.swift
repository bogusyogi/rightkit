import Foundation

/// Millisecond stage marks for one operation at a time, emitted as a single record when it finishes. A
/// mark that arrives after `finish` for the same session is emitted on its own.
public final class StageTimeline: @unchecked Sendable {
    public typealias Record = @Sendable (_ event: String, _ fields: [String: Any]) -> Void

    private let lock = NSLock()
    private let event: String
    private let lateEvent: String
    private let joinWindow: TimeInterval
    private let uptime: @Sendable () -> TimeInterval
    private let record: Record
    private var sessionID: String?
    private var origin: TimeInterval?
    private var stages: [(name: String, ms: Int)] = []
    private var fields: [String: Any] = [:]
    private var finished: (sessionID: String, origin: TimeInterval)?

    /// - Parameter joinWindow: a `begin` within this many seconds of an open timeline of the same session
    ///   adds a stage to it instead of starting over.
    public init(
        event: String = "utterance_timeline",
        lateEvent: String = "utterance_timeline_late",
        joinWindow: TimeInterval = 5,
        uptime: @escaping @Sendable () -> TimeInterval = { ProcessInfo.processInfo.systemUptime },
        record: @escaping Record
    ) {
        self.event = event
        self.lateEvent = lateEvent
        self.joinWindow = joinWindow
        self.uptime = uptime
        self.record = record
    }

    public func begin(sessionID: String?, stage: String) {
        let now = uptime()
        lock.lock(); defer { lock.unlock() }
        if let origin, now - origin < joinWindow,
           self.sessionID == nil || sessionID == nil || self.sessionID == sessionID {
            if self.sessionID == nil { self.sessionID = sessionID }
            stages.append((stage, Int(((now - origin) * 1000).rounded())))
            return
        }
        self.sessionID = sessionID
        origin = now
        stages = [(stage, 0)]
        fields = [:]
    }

    public func mark(_ stage: String, sessionID: String?, fields extra: [String: Any] = [:]) {
        let now = uptime()
        lock.lock()
        if let origin, sessionID == nil || self.sessionID == nil || self.sessionID == sessionID {
            stages.append((stage, Int(((now - origin) * 1000).rounded())))
            fields.merge(extra) { _, new in new }
            lock.unlock()
            return
        }
        let late = finished
        lock.unlock()
        if let late, let sessionID, late.sessionID == sessionID {
            var line = extra
            line["session_id"] = sessionID
            line["stage"] = stage
            line["ms"] = Int(((now - late.origin) * 1000).rounded())
            record(lateEvent, line)
        }
    }

    public func finish(sessionID: String?, outcome: String) {
        lock.lock()
        guard let origin, sessionID == nil || self.sessionID == nil || self.sessionID == sessionID else {
            lock.unlock()
            return
        }
        let id = self.sessionID ?? sessionID ?? ""
        var line = fields
        line["session_id"] = id
        line["outcome"] = outcome
        line["stages"] = stages.map { "\($0.name)=\($0.ms)" }.joined(separator: ",")
        for stage in stages where line["\(stage.name)_ms"] == nil {
            line["\(stage.name)_ms"] = stage.ms
        }
        finished = (id, origin)
        self.origin = nil
        self.sessionID = nil
        stages = []
        fields = [:]
        lock.unlock()
        record(event, line)
    }
}
