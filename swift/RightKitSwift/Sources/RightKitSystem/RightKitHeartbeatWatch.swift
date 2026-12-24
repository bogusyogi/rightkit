#if os(macOS)
import Foundation

/// Tells whether a child that is still running has stopped writing its heartbeat file,
/// `{"ts": <milliseconds>, "pid": <writer>}`.
public struct RightKitHeartbeatWatch {
    public enum Verdict: Equatable, Sendable {
        case fine
        /// The child wrote the old beat and should be restarted. Answered once per cooldown.
        case stalled(age: Int, pid: pid_t)
        /// Something else wrote the old beat; the child is not to blame. Answered once per cooldown.
        case writtenByOther(age: Int, writer: pid_t?, child: pid_t?)
    }

    private let file: URL
    private let suffix: String
    private let staleAfter: TimeInterval
    private let cooldown: TimeInterval
    private var stalledAt = Date.distantPast
    private var otherAt = Date.distantPast

    public init(file: URL, executableSuffix: String, staleAfter: TimeInterval = 90, cooldown: TimeInterval = 600) {
        self.file = file
        suffix = executableSuffix
        self.staleAfter = staleAfter
        self.cooldown = cooldown
    }

    public mutating func check(now: Date = Date()) -> Verdict {
        guard now.timeIntervalSince(stalledAt) >= cooldown,
              let beat = RightKitResidentRecords.object(file, limit: .max),
              let ts = beat["ts"] as? Double else { return .fine }
        return judge(age: now.timeIntervalSince1970 - ts / 1000, writer: (beat["pid"] as? NSNumber)?.int32Value,
                     list: { RightKitProcesses.processes(withExecutableSuffix: $0) }, now: now)
    }

    /// A child younger than the limit has not had the time to beat.
    mutating func judge(
        age: TimeInterval, writer: pid_t?, list: (String) -> [RightKitKernelProcess], now: Date
    ) -> Verdict {
        guard age > staleAfter else { return .fine }
        let children = list(suffix)
        guard let oldest = children.map(\.start).min(), now.timeIntervalSince(oldest) > staleAfter else { return .fine }
        if let writer, children.contains(where: { $0.pid == writer }) {
            stalledAt = now
            return .stalled(age: Int(age), pid: writer)
        }
        guard now.timeIntervalSince(otherAt) >= cooldown else { return .fine }
        otherAt = now
        return .writtenByOther(age: Int(age), writer: writer, child: children.map(\.pid).min())
    }
}
#endif
