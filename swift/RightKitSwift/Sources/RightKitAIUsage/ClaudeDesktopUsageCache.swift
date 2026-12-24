#if os(macOS)
import CRightKitZstd
import Foundation

public struct ClaudeDesktopUsageCache: Sendable {
    public struct Reading: Equatable, Sendable {
        public let response: ClaudeUsageResponse
        public let capturedAt: Date
        public let entry: URL
        public var resets: ResetReading? = nil

        public init(response: ClaudeUsageResponse, capturedAt: Date, entry: URL, resets: ResetReading? = nil) {
            self.response = response
            self.capturedAt = capturedAt
            self.entry = entry
            self.resets = resets
        }

        public func isFresh(at now: Date = Date(), within window: TimeInterval) -> Bool {
            let age = now.timeIntervalSince(capturedAt)
            return age < window && age > -window
        }
    }

    public struct ResetReading: Equatable, Sendable {
        public let value: ClaudeResetCredits?
        public let capturedAt: Date

        public init(value: ClaudeResetCredits?, capturedAt: Date) {
            self.value = value
            self.capturedAt = capturedAt
        }

        public func credits(at now: Date) -> UsageResetCredits? {
            guard capturedAt.timeIntervalSince(now) < 30 * 60,
                  var credits = value?.credits(at: now) else { return nil }
            credits.checkedAt = capturedAt
            return credits
        }
    }

    private enum Decompressed {
        case frame(data: Data, frameSize: Int)
        /// The entry declares more than `maxDecompressedBytes`; not a format change.
        case oversized
        /// No complete frame, or it did not decode.
        case invalid
    }

    public let directory: URL
    private let log: @Sendable (String) -> Void
    private let note: @Sendable (_ understood: Bool) -> Void

    private let remembered = RememberedEntries()

    /// - Parameters:
    ///   - log: receives fixed messages that carry no entry content.
    ///   - note: whether the newest usage entry of a full scan was understood.
    public init(directory: URL,
                log: @escaping @Sendable (String) -> Void,
                note: @escaping @Sendable (_ understood: Bool) -> Void) {
        self.directory = directory
        self.log = log
        self.note = note
    }

    public static let maxEntryBytes = 512 * 1024
    public static let maxEntriesExamined = 400

    public static let fullScanInterval: TimeInterval = 5 * 60
    public static let missRescanInterval: TimeInterval = 2 * 60
    public static let maxDecompressedBytes = 256 * 1024
    public static let maxKeyBytes = 8 * 1024

    public func read(organization: String, now: Date = Date(), fromSource: Bool = false) -> Reading? {
        let clock = Self.monotonicSeconds()
        let known = remembered.state(for: organization)
        if !fromSource, let scannedAt = known.scannedAt {
            let age = clock - scannedAt
            if known.files.isEmpty {
                if age < Self.missRescanInterval { return nil }
            } else if age < Self.fullScanInterval {
                var found: [Found] = []
                var unreported: Bool?
                for entry in known.files {
                    if let hit = reading(from: entry, organization: organization,
                                         now: now, understood: &unreported) {
                        found.append(hit)
                    } else {
                        remembered.forget(entry, for: organization)
                    }
                }
                if let result = Self.combine(found) { return result }
            }
        }
        return fullScan(organization: organization, now: now, clock: clock)
    }

    private func fullScan(organization: String, now: Date, clock: TimeInterval) -> Reading? {
        var found: [Found] = []
        var newestJudged = false
        var newestUnderstood: Bool?
        for entry in recentEntries() {
            guard let owner = usageOrganization(ofEntry: entry),
                  !newestJudged || owner == organization
            else { continue }
            var understood: Bool?
            let hit = reading(from: entry, organization: owner, now: now, understood: &understood)
            if !newestJudged {
                newestJudged = true
                newestUnderstood = understood
            }
            if owner == organization, let hit { found.append(hit) }
        }
        if let newestUnderstood {
            note(newestUnderstood)
        }
        remembered.set(files: found.map(\.reading.entry), scannedAt: clock, for: organization)
        return Self.combine(found)
    }

    private static func combine(_ found: [Found]) -> Reading? {
        let ordered = found.enumerated().sorted {
            $0.element.modified != $1.element.modified
                ? $0.element.modified > $1.element.modified : $0.offset < $1.offset
        }.map(\.element)
        var newest = ordered.first?.reading
        newest?.resets = ordered.lazy.compactMap { $0.reading.resets }.first
        return newest
    }

    private struct Found {
        let reading: Reading
        let modified: Date
    }

    private static func monotonicSeconds() -> TimeInterval {
        TimeInterval(clock_gettime_nsec_np(CLOCK_MONOTONIC)) / 1_000_000_000
    }

    private func recentEntries() -> [URL] {
        guard let handle = opendir(directory.path) else { return [] }
        defer { closedir(handle) }
        let directoryFD = dirfd(handle)

        var newest = Newest(limit: Self.maxEntriesExamined)
        while let entry = readdir(handle) {
            let type = entry.pointee.d_type
            guard type == UInt8(DT_REG) || type == UInt8(DT_UNKNOWN) else { continue }
            let length = Int(entry.pointee.d_namlen)
            guard length > 2 else { continue }
            withUnsafePointer(to: &entry.pointee.d_name) { tuple in
                tuple.withMemoryRebound(to: CChar.self, capacity: length + 1) { name in
                    guard name[length - 2] == 0x5F, name[length - 1] == 0x30, name[0] != 0x2E
                    else { return }
                    var info = stat()
                    guard fstatat(directoryFD, name, &info, AT_SYMLINK_NOFOLLOW) == 0,
                          (info.st_mode & S_IFMT) == S_IFREG,
                          Int64(info.st_size) > Int64(Self.headerBytes),
                          Int64(info.st_size) <= Int64(Self.maxEntryBytes)
                    else { return }
                    let nanos = Int64(info.st_mtimespec.tv_sec) * 1_000_000_000
                        + Int64(info.st_mtimespec.tv_nsec)
                    newest.offer(nanos, name: String(cString: name))
                }
            }
        }
        return newest.items.sorted { $0.nanos > $1.nanos }.map {
            directory.appendingPathComponent($0.name, isDirectory: false)
        }
    }

    private struct Newest {
        let limit: Int
        private(set) var items: [(nanos: Int64, name: String)] = []
        private var oldest = 0

        init(limit: Int) {
            self.limit = limit
            items.reserveCapacity(limit)
        }

        mutating func offer(_ nanos: Int64, name: @autoclosure () -> String) {
            if items.count < limit {
                items.append((nanos, name()))
                if items.count == limit { refreshOldest() }
            } else if nanos > items[oldest].nanos {
                items[oldest] = (nanos, name())
                refreshOldest()
            }
        }

        private mutating func refreshOldest() {
            oldest = items.indices.min { items[$0].nanos < items[$1].nanos } ?? 0
        }
    }

    private final class RememberedEntries: @unchecked Sendable {
        private let lock = NSLock()
        private var files: [String: [URL]] = [:]
        private var scannedAt: [String: TimeInterval] = [:]

        func state(for organization: String) -> (files: [URL], scannedAt: TimeInterval?) {
            lock.lock(); defer { lock.unlock() }
            return (files[organization] ?? [], scannedAt[organization])
        }

        func set(files list: [URL], scannedAt time: TimeInterval, for organization: String) {
            lock.lock(); defer { lock.unlock() }
            files[organization] = list
            scannedAt[organization] = time
        }

        func forget(_ url: URL, for organization: String) {
            lock.lock(); defer { lock.unlock() }
            files[organization]?.removeAll { $0 == url }
        }
    }

    private func reading(from entry: URL, organization: String, now: Date,
                         understood: inout Bool?) -> Found? {
        guard let file = contents(of: entry),
              let parsed = parse(entry: file.bytes, understood: &understood),
              parsed.organization == organization
        else { return nil }

        guard let response = try? ClaudeUsageResponse.decoder.decode(ClaudeUsageResponse.self, from: parsed.body) else {
            log("claude desktop cache: entry body was not a usage response")
            understood = understood ?? false
            return nil
        }
        understood = understood ?? response.recognised
        guard response.hasLimitWindows else { return nil }

        let capturedAt = parsed.date ?? file.modified ?? now
        let result = Reading(
            response: response,
            capturedAt: capturedAt,
            entry: entry,
            resets: response.reportsResetCredits || parsed.requestsResetCredits
                ? ResetReading(value: response.cedarEmber, capturedAt: capturedAt) : nil
        )
        return Found(reading: result, modified: file.modified ?? capturedAt)
    }

    private func usageOrganization(ofEntry entry: URL) -> String? {
        guard let handle = try? FileHandle(forReadingFrom: entry) else { return nil }
        defer { try? handle.close() }

        guard let head = try? handle.read(upToCount: Self.headerBytes + Self.maxKeyBytes),
              let key = Self.key(in: [UInt8](head))
        else { return nil }
        return Self.usageOrganization(inKey: key)
    }

    private func contents(of entry: URL) -> (bytes: Data, modified: Date?)? {
        guard let handle = try? FileHandle(forReadingFrom: entry) else { return nil }
        defer { try? handle.close() }

        guard let bytes = try? handle.read(upToCount: Self.maxEntryBytes) else { return nil }

        var info = stat()
        guard fstat(handle.fileDescriptor, &info) == 0 else { return (bytes, nil) }
        let modified = Date(timeIntervalSince1970:
            TimeInterval(info.st_mtimespec.tv_sec)
            + TimeInterval(info.st_mtimespec.tv_nsec) / 1_000_000_000)
        return (bytes, modified)
    }

    public static let headerBytes = 24
    private static let entryMagic: UInt64 = 0xfcfb_6d1b_a772_5c30
    private static let zstdMagic: [UInt8] = [0x28, 0xb5, 0x2f, 0xfd]

    public struct Parsed: Equatable, Sendable {
        public let body: Data
        public let organization: String
        public let date: Date?
        public let requestsResetCredits: Bool
    }

    public func parse(entry bytes: Data, understood: inout Bool?) -> Parsed? {
        let entry = [UInt8](bytes)

        guard let key = Self.key(in: entry),
              let organization = Self.usageOrganization(inKey: key)
        else { return nil }

        let bodyStart = Self.headerBytes + key.utf8.count
        guard entry.count - bodyStart > Self.zstdMagic.count,
              Array(entry[bodyStart..<(bodyStart + Self.zstdMagic.count)]) == Self.zstdMagic
        else {
            log("claude desktop cache: usage entry is not zstd-encoded")
            understood = understood ?? false
            return nil
        }

        let frame = Array(entry[bodyStart...])
        let body: Data
        let frameSize: Int
        switch decompress(frame, maxBytes: Self.maxDecompressedBytes) {
        case let .frame(data, size):
            body = data
            frameSize = size
        case .oversized:
            return nil
        case .invalid:
            understood = understood ?? false
            return nil
        }
        return Parsed(body: body, organization: organization,
                      date: Self.httpDate(inTrailer: Array(frame[frameSize...])),
                      requestsResetCredits: key.split(separator: "?").dropFirst().first?
                        .split(separator: "&").contains("cedar_ember=1") == true)
    }

    public static func key(in entry: [UInt8]) -> String? {
        guard entry.count > headerBytes,
              readUInt64(entry, at: 0) == entryMagic
        else { return nil }
        let keyLength = Int(readUInt32(entry, at: 12))
        guard keyLength > 0, keyLength <= maxKeyBytes,
              headerBytes + keyLength <= entry.count
        else { return nil }
        return String(bytes: entry[headerBytes..<(headerBytes + keyLength)], encoding: .utf8)
    }

    public static func usageOrganization(inKey key: String) -> String? {
        guard key.contains("claude.ai") || key.contains("anthropic.com") else { return nil }
        guard let organizations = key.range(of: "/api/organizations/") else { return nil }
        let path = key[organizations.upperBound...].prefix { $0 != "?" && $0 != "#" }
        let segments = path.split(separator: "/", omittingEmptySubsequences: false)
        guard segments.count == 2, !segments[0].isEmpty, segments[1] == "usage" else { return nil }
        return String(segments[0])
    }

    public static func httpDate(inTrailer trailer: [UInt8]) -> Date? {
        for name in ["date:", "Date:"] {
            let needle = [0x00] + Array(name.utf8)
            guard let start = firstIndex(of: needle, in: trailer) else { continue }
            let valueStart = start + needle.count
            guard let end = trailer[valueStart...].firstIndex(of: 0x00),
                  let text = String(bytes: trailer[valueStart..<end], encoding: .utf8),
                  let date = httpDateFormatter.date(from: text.trimmingCharacters(in: .whitespaces))
            else { continue }
            return date
        }
        return nil
    }

    private func decompress(_ bytes: [UInt8], maxBytes: Int) -> Decompressed {
        guard !bytes.isEmpty else { return .oversized }

        return bytes.withUnsafeBytes { source -> Decompressed in
            let compressed = ZSTD_findFrameCompressedSize(source.baseAddress, source.count)
            guard ZSTD_isError(compressed) == 0, compressed > 0, compressed <= source.count
            else {
                log("claude desktop cache: no complete zstd frame in entry")
                return .invalid
            }

            let declared = ZSTD_getFrameContentSize(source.baseAddress, source.count)
            if declared != ZSTD_CONTENTSIZE_UNKNOWN, declared != ZSTD_CONTENTSIZE_ERROR,
               declared > UInt64(maxBytes) {
                log("claude desktop cache: entry declares an oversized body")
                return .oversized
            }

            var output = [UInt8](repeating: 0, count: maxBytes)
            let written = output.withUnsafeMutableBytes { destination in
                ZSTD_decompress(destination.baseAddress, destination.count,
                                source.baseAddress, compressed)
            }
            guard ZSTD_isError(written) == 0, written > 0, written <= output.count else {
                log("claude desktop cache: zstd frame did not decode")
                return .invalid
            }
            return .frame(data: Data(output[0..<written]), frameSize: compressed)
        }
    }

    private static func readUInt32(_ bytes: [UInt8], at offset: Int) -> UInt32 {
        var value: UInt32 = 0
        for index in (0..<4).reversed() { value = value << 8 | UInt32(bytes[offset + index]) }
        return value
    }

    private static func readUInt64(_ bytes: [UInt8], at offset: Int) -> UInt64 {
        var value: UInt64 = 0
        for index in (0..<8).reversed() { value = value << 8 | UInt64(bytes[offset + index]) }
        return value
    }

    private static func firstIndex(of needle: [UInt8], in haystack: [UInt8]) -> Int? {
        guard !needle.isEmpty, haystack.count >= needle.count else { return nil }
        for start in 0...(haystack.count - needle.count) {
            if Array(haystack[start..<(start + needle.count)]) == needle { return start }
        }
        return nil
    }

    private static let httpDateFormatter: DateFormatter = {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.timeZone = TimeZone(identifier: "GMT")
        formatter.dateFormat = "EEE, dd MMM yyyy HH:mm:ss zzz"
        return formatter
    }()
}
#endif
