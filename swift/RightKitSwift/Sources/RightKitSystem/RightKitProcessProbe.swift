#if os(macOS)
import Foundation

/// The command-line form of `RightKitProcessSample`: `<program> --pid N` prints one line of JSON about that
/// process. The exit code is 0 for a sample, 1 when there is none, 2 for wrong arguments and 3 when the pid
/// changed hands during the read.
public enum RightKitProcessProbe {
    /// `program` names the command in its messages; `kind` is the document's `kind` field.
    public static func run(arguments: [String], program: String, kind: String) -> Int32 {
        guard let pid = pid(in: arguments) else {
            FileHandle.standardError.write(Data("usage: \(program) --pid N\n".utf8))
            return 2
        }
        let report = report(pid: pid, Result { try RightKitProcessSample.read(pid: pid) })
        guard let text = line(report.body, kind: kind) else {
            FileHandle.standardError.write(Data("\(program): cannot encode output\n".utf8))
            return 1
        }
        print(text)
        return report.exitCode
    }

    static func pid(in arguments: [String]) -> pid_t? {
        guard arguments.count == 3, arguments[1] == "--pid", let value = Int32(arguments[2]), value > 0 else { return nil }
        return value
    }

    static func report(
        pid: pid_t, _ result: Result<RightKitProcessSample, any Error>
    ) -> (body: [String: Any], exitCode: Int32) {
        func time(_ t: RightKitProcessSample.StartTime) -> [String: Any] { ["sec": t.sec, "usec": t.usec] }
        do {
            let sample = try result.get()
            let ports: [String: Any] = sample.machPorts.map { ["available": true, "count": $0] }
                ?? ["available": false, "reason": "task_for_pid_not_allowed"]
            return ([
                "status": "ok",
                "pid": pid,
                "start_time": time(sample.start),
                "physical_footprint_bytes": sample.physicalFootprint,
                "resident_bytes": sample.residentSize,
                "user_cpu_ns": sample.userTime,
                "system_cpu_ns": sample.systemTime,
                "mach_ports": ports,
            ], 0)
        } catch RightKitProcessSample.Failure.vanished {
            return (["status": "vanished", "pid": pid], 1)
        } catch RightKitProcessSample.Failure.reused(let before, let after) {
            return (["status": "pid_reused", "pid": pid, "start_time": time(before), "start_time_after": time(after)], 3)
        } catch RightKitProcessSample.Failure.unavailable(let reason) {
            return (["status": "unavailable", "pid": pid, "reason": reason], 1)
        } catch {
            return (["status": "unavailable", "pid": pid, "reason": "unexpected_error"], 1)
        }
    }

    static func line(_ body: [String: Any], kind: String) -> String? {
        var document = body
        document["schema_version"] = 1
        document["kind"] = kind
        guard let data = try? JSONSerialization.data(withJSONObject: document, options: [.sortedKeys]) else { return nil }
        return String(data: data, encoding: .utf8)
    }
}
#endif
