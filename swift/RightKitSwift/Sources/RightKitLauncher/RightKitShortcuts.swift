#if os(macOS)
import Foundation

/// The user's Shortcuts, listed and run through `/usr/bin/shortcuts`.
@MainActor
public final class RightKitShortcuts {
    public private(set) var names: [String] = []
    private var fetchedAt: Date?
    private var fetching = false
    public var onUpdate: (() -> Void)?

    public init() {}

    public func refreshIfStale() {
        if fetching { return }
        if let fetchedAt, Date().timeIntervalSince(fetchedAt) < 600 { return }
        fetching = true
        DispatchQueue.global(qos: .utility).async { [weak self] in
            let found = RightKitShortcuts.list()
            DispatchQueue.main.async { [weak self] in
                MainActor.assumeIsolated {
                    guard let self else { return }
                    self.fetching = false
                    self.fetchedAt = Date()
                    if found != self.names {
                        self.names = found
                        self.onUpdate?()
                    }
                }
            }
        }
    }

    public nonisolated static func list() -> [String] {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/usr/bin/shortcuts")
        process.arguments = ["list"]
        let pipe = Pipe()
        process.standardOutput = pipe
        process.standardError = FileHandle.nullDevice
        do {
            try process.run()
        } catch {
            return []
        }
        let data = pipe.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        return String(decoding: data, as: UTF8.self)
            .split(separator: "\n")
            .map { $0.trimmingCharacters(in: .whitespaces) }
            .filter { !$0.isEmpty }
    }

    public nonisolated static func run(_ name: String) {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/usr/bin/shortcuts")
        process.arguments = ["run", name]
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        try? process.run()
    }
}
#endif
