import Foundation

/// A fire-and-forget event trace over `JSONLDiagnosticStore` that keeps JSON value types.
/// Fields are written as given (no redaction): record only values that are safe to keep on the device.
public final class TraceRecorder: @unchecked Sendable {
    private static let processLaunchID = UUID().uuidString.lowercased()
    private static let processLaunchStartedAt = ProcessInfo.processInfo.systemUptime

    private let queue: DispatchQueue
    private let options: StoreOptions
    private let fileURL: @Sendable () -> URL?
    private let afterWrite: (@Sendable () -> Bool)?
    /// Touched only on `queue`.
    private var didRunAfterWrite = false

    /// - Parameters:
    ///   - fileURL: resolved on the trace queue for every record; nil drops the record.
    ///   - afterWrite: run after a successful write until it first returns true.
    public init(
        queueLabel: String,
        maxBytes: Int = 256 * 1024,
        trimsOnLineBoundary: Bool = true,
        fileURL: @escaping @Sendable () -> URL?,
        afterWrite: (@Sendable () -> Bool)? = nil
    ) {
        queue = DispatchQueue(label: queueLabel, qos: .utility)
        options = StoreOptions(redaction: .none, maxBytes: maxBytes, trimsOnLineBoundary: trimsOnLineBoundary)
        self.fileURL = fileURL
        self.afterWrite = afterWrite
    }

    /// A trace file in an App Group container. The container is excluded from backup after the
    /// first write that manages it.
    public convenience init(
        queueLabel: String,
        maxBytes: Int = 256 * 1024,
        trimsOnLineBoundary: Bool = true,
        appGroup: String,
        relativePath: String,
        excludeFromBackup: @escaping @Sendable (URL) -> Bool
    ) {
        let container: @Sendable () -> URL? = {
            FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: appGroup)
        }
        self.init(
            queueLabel: queueLabel,
            maxBytes: maxBytes,
            trimsOnLineBoundary: trimsOnLineBoundary,
            fileURL: { container()?.appendingPathComponent(relativePath) },
            afterWrite: { container().map(excludeFromBackup) ?? false }
        )
    }

    /// `record` with this process's `launch_id` and the milliseconds since its first launch record.
    public func recordLaunch(_ event: String, fields: [String: Any] = [:]) {
        var launchFields = fields
        launchFields["launch_id"] = Self.processLaunchID
        launchFields["uptime_ms"] = max(
            0,
            Int((ProcessInfo.processInfo.systemUptime - Self.processLaunchStartedAt) * 1_000)
        )
        record(event, fields: launchFields)
    }

    /// Stamps and serialises on the calling thread, then writes on the trace queue.
    public func record(_ event: String, fields: [String: Any] = [:]) {
        guard let line = JSONLDiagnosticStore.objectLine(event: event, fields: fields, timestamp: Date()) else {
            return
        }
        queue.async { [self] in
            guard let url = fileURL() else { return }
            guard JSONLDiagnosticStore(fileURL: url, options: options).write(line: line) else { return }
            if !didRunAfterWrite, let afterWrite { didRunAfterWrite = afterWrite() }
        }
    }

    /// Returns once every record made before this call has been attempted.
    public func flush() {
        queue.sync {}
    }
}
