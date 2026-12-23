#if os(macOS)
import AppKit
import Foundation

public enum RightKitTerminalTabFocus {
    public static func selectTab(bundleID: String?, pid: pid_t, tty: String?, cwd: String?,
                                 report: (String) -> Void) -> Bool {
        switch bundleID {
        case "com.cmuxterm.app":
            if let surface = cmuxSurfaceID(of: pid) {
                return selectCmuxTerminal(matching: "id of term is \"\(appleScriptEscaped(surface))\"", report: report)
            }
            guard let cwd else { return false }
            let condition = cmuxPathCandidates(cwd)
                .map { "working directory of term is \"\(appleScriptEscaped($0))\"" }
                .joined(separator: " or ")
            return selectCmuxTerminal(matching: condition, report: report)
        case "com.apple.Terminal":
            guard let tty else { return false }
            return runOsascript(report: report, """
                tell application "Terminal"
                  repeat with w in windows
                    repeat with t in tabs of w
                      if tty of t is "/dev/\(appleScriptEscaped(tty))" then
                        set selected of t to true
                        set index of w to 1
                        return "found"
                      end if
                    end repeat
                  end repeat
                end tell
                """)
        case "com.googlecode.iterm2":
            guard let tty else { return false }
            return runOsascript(report: report, """
                tell application "iTerm2"
                  repeat with w in windows
                    repeat with t in tabs of w
                      repeat with s in sessions of t
                        if tty of s is "/dev/\(appleScriptEscaped(tty))" then
                          select s
                          select t
                          select w
                          return "found"
                        end if
                      end repeat
                    end repeat
                  end repeat
                end tell
                """)
        case "com.mitchellh.ghostty":
            guard let cwd else { return false }
            let condition = cmuxPathCandidates(cwd)
                .map { "working directory of term is \"\(appleScriptEscaped($0))\"" }
                .joined(separator: " or ")
            return runOsascript(report: report, """
                tell application "Ghostty"
                  repeat with w in windows
                    repeat with t in tabs of w
                      repeat with term in terminals of t
                        if \(condition) then
                          focus term
                          return "found"
                        end if
                      end repeat
                    end repeat
                  end repeat
                end tell
                """)
        default:
            return false
        }
    }

    private static func selectCmuxTerminal(matching condition: String, report: (String) -> Void) -> Bool {
        return runOsascript(report: report, """
            tell application "cmux"
              repeat with w in windows
                repeat with t in tabs of w
                  repeat with term in terminals of t
                    if \(condition) then
                      select tab t
                      focus term
                      activate window w
                      return "found"
                    end if
                  end repeat
                end repeat
              end repeat
            end tell
            """)
    }

    public static func cmuxSurfaceID(of pid: pid_t) -> String? {
        for candidate in RightKitSessionFocus.ancestry(of: pid) {
            for entry in environment(of: candidate) {
                guard entry.hasPrefix("CMUX_SURFACE_ID=") else { continue }
                let value = String(entry.dropFirst("CMUX_SURFACE_ID=".count))
                if !value.isEmpty { return value }
            }
        }
        return nil
    }

    public static func environment(of pid: pid_t) -> [String] {
        var mib: [Int32] = [CTL_KERN, KERN_PROCARGS2, pid]
        var size = 0
        guard sysctl(&mib, 3, nil, &size, nil, 0) == 0, size > MemoryLayout<Int32>.size
        else { return [] }
        var buffer = [CChar](repeating: 0, count: size)
        guard sysctl(&mib, 3, &buffer, &size, nil, 0) == 0 else { return [] }
        var strings: [String] = []
        buffer.withUnsafeBytes { raw in
            var offset = MemoryLayout<Int32>.size
            while offset < raw.count {
                guard let nul = raw[offset...].firstIndex(of: 0) else { break }
                if nul == offset {
                    offset += 1
                    continue
                }
                if let string = String(bytes: raw[offset..<nul], encoding: .utf8) {
                    strings.append(string)
                }
                offset = nul + 1
            }
        }
        return strings
    }

    public static func cmuxPathCandidates(_ cwd: String) -> [String] {
        var candidates = [cwd]
        let resolved = URL(fileURLWithPath: cwd).resolvingSymlinksInPath().path
        if resolved != cwd { candidates.append(resolved) }
        for path in [cwd, resolved] {
            if path.hasPrefix("/private/") {
                candidates.append(String(path.dropFirst("/private".count)))
            } else {
                candidates.append("/private" + path)
            }
        }
        var seen = Set<String>()
        return candidates.filter { seen.insert($0).inserted }
    }

    public static func appleScriptEscaped(_ value: String) -> String {
        value.replacingOccurrences(of: "\\", with: "\\\\")
            .replacingOccurrences(of: "\"", with: "\\\"")
    }

    public static func run(_ launchPath: String, _ arguments: [String],
                           timeout: TimeInterval = 3, report: (String) -> Void) -> String? {
        let process = Process()
        let pipe = Pipe()
        let errorPipe = Pipe()
        process.executableURL = URL(fileURLWithPath: launchPath)
        process.arguments = arguments
        process.standardOutput = pipe
        process.standardError = errorPipe
        do {
            try process.run()
        } catch {
            report("tab focus: cannot launch \(launchPath): \(error.localizedDescription)")
            return nil
        }

        let collected = Mutex(Data())
        let drained = DispatchSemaphore(value: 0)
        DispatchQueue.global().async {
            collected.withLock { $0 = pipe.fileHandleForReading.readDataToEndOfFile() }
            drained.signal()
        }
        let deadline = Date().addingTimeInterval(timeout)
        while process.isRunning && Date() < deadline {
            Thread.sleep(forTimeInterval: 0.01)
        }
        if process.isRunning {
            process.terminate()
            return nil
        }
        _ = drained.wait(timeout: .now() + 1)
        guard process.terminationStatus == 0 else {
            let stderr = String(data: errorPipe.fileHandleForReading.readDataToEndOfFile(),
                                encoding: .utf8) ?? ""
            report("tab focus: \(arguments.first ?? "") exited \(process.terminationStatus): \(stderr.prefix(300))")
            return nil
        }
        return collected.withLock { String(data: $0, encoding: .utf8) }
    }

    private static func runOsascript(report: (String) -> Void, _ script: String) -> Bool {
        run("/usr/bin/osascript", ["-e", script], report: report).map { $0.contains("found") } ?? false
    }

    private final class Mutex<Value>: @unchecked Sendable {
        private var value: Value
        private let lock = NSLock()
        init(_ value: Value) { self.value = value }
        func withLock<T>(_ body: (inout Value) -> T) -> T {
            lock.lock()
            defer { lock.unlock() }
            return body(&value)
        }
    }
}
#endif
