#if os(macOS)
import AppKit
import Foundation
import Security

/// Who a process is, by its code signature.
public enum RightKitCodeIdentity {
    /// Whether the process that started this one runs `executable` and satisfies `requirement`. The
    /// parent is named by pid, so its identity is read again after the check.
    @MainActor
    public static func parentIs(_ executable: URL, requirement: String) -> Bool {
        let pid = getppid()
        guard pid > 1, let caller = NSRunningApplication(processIdentifier: pid),
              let running = caller.executableURL,
              canonical(running) == canonical(executable),
              satisfies([kSecGuestAttributePid: NSNumber(value: pid)], requirement: requirement)
        else { return false }
        return getppid() == pid
    }

    /// Whether the running code that `attributes` name satisfies `requirement`.
    static func satisfies(_ attributes: [CFString: Any], requirement: String) -> Bool {
        var parsed: SecRequirement?
        var code: SecCode?
        guard SecRequirementCreateWithString(requirement as CFString, [], &parsed) == errSecSuccess,
              let compiled = parsed,
              SecCodeCopyGuestWithAttributes(nil, attributes as CFDictionary, [], &code) == errSecSuccess,
              let guest = code
        else { return false }
        return SecCodeCheckValidity(guest, [], compiled) == errSecSuccess
    }

    private static func canonical(_ url: URL) -> URL {
        url.resolvingSymlinksInPath().standardizedFileURL
    }
}
#endif
