import Foundation

#if os(macOS)
public enum RightKitStaleFolderSampler {
    private static let gap: TimeInterval = 86_400
    private static let keep = 60
    private static let minimumAge: TimeInterval = 86_400

    private struct Sample: Codable {
        let at: UInt64
        let count: UInt64
    }

    private struct Log: Codable {
        var samples: [Sample] = []
    }

    public static func sampleIfDue(now: Date = Date(), folderName: String, prefix: String, log file: URL) {
        var log = (try? Data(contentsOf: file))
            .flatMap { try? JSONDecoder().decode(Log.self, from: $0) } ?? Log()
        let stamp = UInt64(now.timeIntervalSince1970)
        if let last = log.samples.last, stamp < last.at &+ UInt64(gap) { return }

        let count = staleCount(now: now, folderName: folderName, prefix: prefix)
        log.samples.append(Sample(at: stamp, count: UInt64(count)))
        if log.samples.count > keep {
            log.samples.removeFirst(log.samples.count - keep)
        }
        guard count > 0 || log.samples.count > 1,
              let body = try? JSONEncoder().encode(log)
        else { return }
        try? FileManager.default.createDirectory(at: file.deletingLastPathComponent(),
                                                 withIntermediateDirectories: true)
        try? body.write(to: file, options: .atomic)
    }

    private static func staleCount(now: Date, folderName: String, prefix: String) -> Int {
        let temporary = URL(fileURLWithPath: NSTemporaryDirectory(), isDirectory: true)
        let cache = temporary.deletingLastPathComponent().appendingPathComponent("C", isDirectory: true)
        let folder = cache.appendingPathComponent(folderName, isDirectory: true)
        let entries = (try? FileManager.default.contentsOfDirectory(
            at: folder, includingPropertiesForKeys: [.contentModificationDateKey],
            options: [.skipsHiddenFiles])) ?? []
        return entries.filter { entry in
            guard entry.lastPathComponent.hasPrefix(prefix),
                  let modified = try? entry.resourceValues(forKeys: [.contentModificationDateKey])
                    .contentModificationDate
            else { return false }
            return now.timeIntervalSince(modified) >= minimumAge
        }.count
    }
}
#endif
