import Foundation
import os

/// An event log in the system log and in `Library/Logs/<fileName>`. A full file is renamed to `<fileName>.1`,
/// replacing the one before. Callers redact what they pass in; the system log keeps the text private.
public final class SizeCappedLog: Sendable {
    public let logger: Logger
    public let maxFileBytes: UInt64
    private let fileName: String
    private let category: String
    private let queue: DispatchQueue

    public init(subsystem: String, category: String, fileName: String, maxFileBytes: UInt64 = 256 * 1024) {
        logger = Logger(subsystem: subsystem, category: category)
        self.maxFileBytes = maxFileBytes
        self.fileName = fileName
        self.category = category
        queue = DispatchQueue(label: "\(subsystem).\(category)-log", qos: .utility)
    }

    public var fileURL: URL? {
        FileManager.default.urls(for: .libraryDirectory, in: .userDomainMask).first?
            .appendingPathComponent("Logs", isDirectory: true)
            .appendingPathComponent(fileName)
    }

    public func event(_ name: String, _ detail: String = "", failed: Bool = false) {
        let text = detail.isEmpty ? name : "\(name) \(detail)"
        if failed {
            logger.error("\(text, privacy: .private)")
        } else {
            logger.notice("\(text, privacy: .private)")
        }
        let stamp = Date().formatted(.iso8601.year().month().day().time(includingFractionalSeconds: true))
        let line = "\(stamp) \(failed ? "ERR" : "ok ") \(text)\n"
        queue.async { self.append(line) }
    }

    private func append(_ line: String) {
        guard let url = fileURL else { return }
        let files = FileManager.default
        do {
            try files.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            if let size = (try? files.attributesOfItem(atPath: url.path)[.size] as? NSNumber)?.uint64Value,
               size >= maxFileBytes {
                let previous = url.appendingPathExtension("1")
                try? files.removeItem(at: previous)
                try files.moveItem(at: url, to: previous)
            }
            if files.fileExists(atPath: url.path) {
                try files.setAttributes([.protectionKey: FileProtectionType.completeUntilFirstUserAuthentication],
                                        ofItemAtPath: url.path)
            } else {
                files.createFile(atPath: url.path, contents: nil,
                                 attributes: [.protectionKey: FileProtectionType.completeUntilFirstUserAuthentication])
            }
            let handle = try FileHandle(forWritingTo: url)
            defer { try? handle.close() }
            try handle.seekToEnd()
            try handle.write(contentsOf: Data(line.utf8))
        } catch {
            logger.error("\(self.category, privacy: .public) log file not written: \(String(describing: (error as NSError).code), privacy: .public)")
        }
    }
}
