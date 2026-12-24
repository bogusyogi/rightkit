import Foundation

#if os(macOS)

/// Readers for the small JSON records a resident engine keeps in its state folder. Every read is
/// bounded in size, and a record that is missing, oversized or malformed reads as absent.
public enum RightKitResidentRecords {
    /// A record older than this is not a heartbeat.
    public static let freshMilliseconds: Double = 30_000

    static func object(_ file: URL, limit: Int) -> [String: Any]? {
        guard let data = try? Data(contentsOf: file), data.count <= limit else { return nil }
        return (try? JSONSerialization.jsonObject(with: data)) as? [String: Any]
    }

    /// Whether a stop was requested (`requestedMs`) at or after `since`.
    public static func stopRequested(file: URL, since: Date) -> Bool {
        guard let json = object(file, limit: 4096),
              let at = (json["requestedMs"] as? NSNumber)?.doubleValue else { return false }
        return at >= since.timeIntervalSince1970 * 1000
    }

    /// The record of a process that runs and wrote it in the last 30 s, with its pid.
    private static func live(_ file: URL, role: String?, now: Date) -> (pid: pid_t, json: [String: Any])? {
        guard let json = object(file, limit: role == nil ? 65536 : 16384),
              role == nil || json["role"] as? String == role,
              let pid = (json["pid"] as? NSNumber)?.int32Value, pid > 1,
              let updated = (json["updated_ms"] as? NSNumber)?.doubleValue,
              now.timeIntervalSince1970 * 1000 - updated <= freshMilliseconds,
              RightKitProcesses.exists(pid: pid) else { return nil }
        return (pid, json)
    }

    /// The pid of a live holder whose record says `role`, any role when nil, and was updated in the last 30 s.
    public static func holderPid(file: URL, role: String?, now: Date = Date()) -> pid_t? {
        live(file, role: role, now: now)?.pid
    }

    /// What a live record says under `state.<name>`, up to 300 characters and "" when it says nothing; nil
    /// when the record is not live.
    public static func published(_ name: String, file: URL, role: String? = nil, now: Date = Date()) -> String? {
        live(file, role: role, now: now).map {
            (($0.json["state"] as? [String: Any])?[name] as? String).map { String($0.prefix(300)) } ?? ""
        }
    }

    /// Whether a state file has `<section>.enabled` set to false.
    public static func isOff(_ section: String, file: URL) -> Bool {
        (object(file, limit: .max)?[section] as? [String: Any])?["enabled"] as? Bool == false
    }

    /// The live process named by the resident record, with the service it says it is.
    public static func resident(file: URL) -> (pid: pid_t, service: String)? {
        guard let json = object(file, limit: 16384),
              let pid = (json["pid"] as? NSNumber)?.int32Value, pid > 1,
              RightKitProcesses.exists(pid: pid) else { return nil }
        let service = ((json["state"] as? [String: Any])?["service"] as? String).map { String($0.prefix(64)) }
        return (pid, service ?? "unknown")
    }

    public static func heartbeatIsFresh(file: URL, now: Date = Date()) -> Bool {
        live(file, role: nil, now: now) != nil
    }

    /// Seconds the resident record says a request has been held, when its phase is `stalled`.
    public static func stallSeconds(file: URL) -> Int? {
        guard let json = object(file, limit: 65536),
              let state = json["state"] as? [String: Any],
              state["phase"] as? String == "stalled" else { return nil }
        return ((state["stalledMs"] as? NSNumber)?.intValue ?? 0) / 1000
    }

    /// Seconds left of a crash pause written by the supervising process `supervisorPid`.
    public static func pauseSeconds(file: URL, supervisorPid: pid_t?, now: Date = Date()) -> Int? {
        guard let supervisorPid,
              let json = object(file, limit: 16384),
              (json["version"] as? NSNumber)?.intValue == 2,
              (json["pid"] as? NSNumber)?.int32Value == supervisorPid else { return nil }
        let nowMs = now.timeIntervalSince1970 * 1000
        var untilMs: Double?
        if let latched = (json["latchedUntilMs"] as? NSNumber)?.doubleValue, latched > nowMs {
            untilMs = latched
        } else if let last = (json["exhaustedMs"] as? [NSNumber])?.last?.doubleValue, last + 30_000 > nowMs {
            untilMs = last + 30_000
        }
        guard let untilMs else { return nil }
        return Int(((untilMs - nowMs) / 1000).rounded(.up))
    }
}
#endif
