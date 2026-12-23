import Foundation

public struct RightKitPiSessionRead {
    public var completedUsageProviderIDs: Set<String> = []
    public var activityEvents: [RightKitPiActivityEvent] = []
}

public struct RightKitPiActivityEvent {
    public let sessionPath: String
    public let providerID: String
    public let model: String
    public let timestamp: Date
    public let isBusy: Bool
}

public final class RightKitPiSessionTailReader {
    private struct Cursor {
        var offset: UInt64
        var remainder = Data()
        var provider: String?
        var model: String?
    }

    private static let firstReadLimit: UInt64 = 512 * 1024
    private let startedAt: TimeInterval
    private let activityProviderID: (String, String) -> String?
    private let usageProviderID: (String) -> String?
    private var cursors: [String: Cursor] = [:]
    private var seen = Set<String>()
    private var seenOrder: [String] = []

    public init(startedAt: Date = Date(),
                activityProviderID: @escaping (_ provider: String, _ model: String) -> String?,
                usageProviderID: @escaping (_ provider: String) -> String?) {
        self.startedAt = startedAt.timeIntervalSince1970
        self.activityProviderID = activityProviderID
        self.usageProviderID = usageProviderID
    }

    public func consume(_ url: URL) -> RightKitPiSessionRead {
        guard let size = fileSize(url), let handle = try? FileHandle(forReadingFrom: url) else {
            return RightKitPiSessionRead()
        }
        defer { try? handle.close() }

        let existing = cursors[url.path]
        let start: UInt64
        var cursor: Cursor
        var discardFirstFragment = false
        if let existing, size >= existing.offset {
            start = existing.offset
            cursor = existing
        } else {
            start = size > Self.firstReadLimit ? size - Self.firstReadLimit : 0
            cursor = Cursor(offset: start)
            discardFirstFragment = start > 0
        }
        guard start <= size, (try? handle.seek(toOffset: start)) != nil else {
            return RightKitPiSessionRead()
        }
        let byteCount = Int(size - start)
        var appended = Data()
        appended.reserveCapacity(byteCount)
        while appended.count < byteCount {
            guard let chunk = try? handle.read(upToCount: byteCount - appended.count),
                  !chunk.isEmpty else { break }
            appended.append(chunk)
        }
        guard appended.count == byteCount else { return RightKitPiSessionRead() }

        var bytes = cursor.remainder
        bytes.append(appended)
        let parts = bytes.split(separator: UInt8(ascii: "\n"), omittingEmptySubsequences: false)
        var lines = parts.dropLast(1).map { Data($0) }
        cursor.remainder = parts.last.map { Data($0) } ?? Data()
        if discardFirstFragment, !lines.isEmpty { lines.removeFirst() }

        var result = RightKitPiSessionRead()
        for line in lines {
            guard let record = PiSessionRecord(line: line) else { continue }
            if let provider = record.provider { cursor.provider = provider }
            if let model = record.model { cursor.model = model }
            guard record.timestamp >= startedAt, remember(record.id) else { continue }

            let provider = record.provider ?? cursor.provider
            let model = record.model ?? cursor.model
            guard let provider, let model,
                  let activityProvider = activityProviderID(provider, model) else { continue }

            switch record.kind {
            case .user:
                result.activityEvents.append(RightKitPiActivityEvent(
                    sessionPath: url.path,
                    providerID: activityProvider,
                    model: model,
                    timestamp: Date(timeIntervalSince1970: record.timestamp),
                    isBusy: true
                ))
            case let .assistant(stopReason):
                let isBusy = stopReason == "toolUse" || stopReason == "pending"
                result.activityEvents.append(RightKitPiActivityEvent(
                    sessionPath: url.path,
                    providerID: activityProvider,
                    model: model,
                    timestamp: Date(timeIntervalSince1970: record.timestamp),
                    isBusy: isBusy
                ))
                if !isBusy,
                   let usageProvider = usageProviderID(provider) {
                    result.completedUsageProviderIDs.insert(usageProvider)
                }
            case .modelChange:
                break
            }
        }
        cursor.offset = size
        cursors[url.path] = cursor
        return result
    }

    private func fileSize(_ url: URL) -> UInt64? {
        let attributes = try? FileManager.default.attributesOfItem(atPath: url.path)
        return (attributes?[.size] as? NSNumber)?.uint64Value
    }

    private func remember(_ id: String) -> Bool {
        guard seen.insert(id).inserted else { return false }
        seenOrder.append(id)
        if seenOrder.count > 512 {
            let evicted = seenOrder.prefix(seenOrder.count - 512)
            seen.subtract(evicted)
            seenOrder.removeFirst(evicted.count)
        }
        return true
    }
}

private struct PiSessionRecord {
    enum Kind {
        case modelChange
        case user
        case assistant(stopReason: String)
    }

    let id: String
    let kind: Kind
    let provider: String?
    let model: String?
    let timestamp: TimeInterval

    init?(line: Data) {
        guard let root = try? JSONSerialization.jsonObject(with: line) as? [String: Any],
              let type = root["type"] as? String,
              let id = root["id"] as? String else { return nil }
        self.id = id

        if type == "model_change",
           let provider = root["provider"] as? String,
           let model = root["modelId"] as? String {
            kind = .modelChange
            self.provider = provider
            self.model = model
            timestamp = 0
            return
        }

        guard type == "message",
              let message = root["message"] as? [String: Any],
              let role = message["role"] as? String,
              let milliseconds = message["timestamp"] as? NSNumber else { return nil }
        provider = message["provider"] as? String
        model = message["model"] as? String
        timestamp = milliseconds.doubleValue / 1000
        switch role {
        case "user":
            kind = .user
        case "assistant":
            guard let stopReason = message["stopReason"] as? String else { return nil }
            kind = .assistant(stopReason: stopReason)
        default:
            return nil
        }
    }
}
