#if os(macOS)
import Foundation

extension ForeignGenericPassword {
    /// Where the most recently written item under any of several services is.
    public struct Located: Sendable {
        public let modifiedAt: Date?
        public let persistentRef: Data
        public let service: String
    }

    public static func newest(services: [String], account: String? = nil) -> Located? {
        services
            .compactMap { service -> Located? in
                guard case .success(let items) = matches(service: service, account: account),
                      let first = items.first
                else { return nil }
                return Located(modifiedAt: first.modifiedAt, persistentRef: first.persistentRef, service: first.service)
            }
            .max { ($0.modifiedAt ?? .distantPast) < ($1.modifiedAt ?? .distantPast) }
    }

    /// Reads through Apple's `security` tool, for an item whose access list names that tool. Callers
    /// decide whether the user agreed to this.
    public static func readWithSecurityTool(service: String, account: String) -> Data? {
        let tool = Process()
        tool.executableURL = URL(fileURLWithPath: "/usr/bin/security")
        tool.arguments = ["find-generic-password", "-a", account, "-s", service, "-w"]
        let out = Pipe()
        tool.standardOutput = out
        tool.standardError = FileHandle.nullDevice
        do { try tool.run() } catch { return nil }
        let data = out.fileHandleForReading.readDataToEndOfFile()
        tool.waitUntilExit()
        guard tool.terminationStatus == 0 else { return nil }
        var trimmed = data
        while trimmed.last == 0x0A || trimmed.last == 0x0D { trimmed.removeLast() }
        return trimmed.isEmpty ? nil : trimmed
    }
}
#endif
