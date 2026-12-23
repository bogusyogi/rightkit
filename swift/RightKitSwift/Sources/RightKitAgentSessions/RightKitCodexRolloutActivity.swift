import Foundation

public struct RightKitCodexRolloutActivity {
    public enum State: Equatable, Sendable {
        case busy
        case success
    }

    private static let windowBytes: UInt64 = 256 * 1024
    private static let maxWindows = 4

    public static func state(from url: URL) -> State? {
        guard let found = scan(from: url) else { return nil }
        return state(of: found.event)
    }

    public enum Event: Sendable { case started, complete, aborted }

    public struct Scan: Sendable {
        public var event: Event?
        public var lineStart: UInt64
        public var size: UInt64
    }

    private static func state(of event: Event?) -> State? {
        switch event {
        case .started: return .busy
        case .complete: return .success
        case .aborted, .none: return nil
        }
    }

    private static func classify(_ line: Data) -> Event? {
        guard let record = try? JSONSerialization.jsonObject(with: line) as? [String: Any],
              record["type"] as? String == "event_msg",
              let payload = record["payload"] as? [String: Any],
              let type = payload["type"] as? String else { return nil }
        switch type {
        case "task_started": return .started
        case "task_complete": return .complete
        case "turn_aborted": return .aborted
        default: return nil
        }
    }

    public static func scan(from url: URL) -> Scan? {
        guard let handle = try? FileHandle(forReadingFrom: url) else { return nil }
        defer { try? handle.close() }
        guard var windowEnd = try? handle.seekToEnd() else { return nil }
        let size = windowEnd

        var carried = Data()
        var windows = 0
        while windowEnd > 0, windows < maxWindows {
            windows += 1
            let windowStart = windowEnd > windowBytes ? windowEnd - windowBytes : 0
            guard (try? handle.seek(toOffset: windowStart)) != nil else { return nil }

            var window = Data()
            window.reserveCapacity(Int(windowEnd - windowStart))
            while window.count < Int(windowEnd - windowStart) {
                guard let chunk = try? handle.read(
                    upToCount: Int(windowEnd - windowStart) - window.count
                ) else { return nil }
                if chunk.isEmpty { break }
                window.append(chunk)
            }
            if window.count == Int(windowEnd - windowStart) {
                window.append(carried)
            }

            let startsOnALineBreak = window.first == UInt8(ascii: "\n")
            var lines = window.split(separator: UInt8(ascii: "\n"), omittingEmptySubsequences: true)
            carried = windowStart > 0 && !startsOnALineBreak && !lines.isEmpty
                ? Data(lines.removeFirst()) : Data()

            for line in lines.reversed() {
                guard let event = classify(Data(line)) else { continue }
                return Scan(event: event, lineStart: windowStart + UInt64(line.startIndex), size: size)
            }
            windowEnd = windowStart
        }
        return Scan(event: nil, lineStart: 0, size: size)
    }

    public struct Tail: Sendable {
        var inode: UInt64
        var created: Date?
        var committed: UInt64
        var event: Event?
        var eventStart: UInt64
    }

    private static var horizonBytes: UInt64 { windowBytes * UInt64(maxWindows) }

    public static func incrementalState(from url: URL, tail: inout Tail?) -> State? {
        let attributes = try? FileManager.default.attributesOfItem(atPath: url.path)
        guard let size = (attributes?[.size] as? NSNumber)?.uint64Value else {
            tail = nil
            return state(from: url)
        }
        let inode = (attributes?[.systemFileNumber] as? NSNumber)?.uint64Value ?? 0
        let created = attributes?[.creationDate] as? Date

        if var held = tail, held.inode == inode, held.created == created,
           size >= held.committed, size - held.committed <= horizonBytes,
           let data = read(url, from: held.committed, to: size) {
            var position = data.startIndex
            while let newline = data[position...].firstIndex(of: UInt8(ascii: "\n")) {
                if let event = classify(Data(data[position..<newline])) {
                    held.event = event
                    held.eventStart = held.committed + UInt64(position - data.startIndex)
                }
                position = newline + 1
            }
            let tentativeStart = held.committed + UInt64(position - data.startIndex)
            held.committed = tentativeStart
            tail = held
            if position < data.endIndex, let event = classify(Data(data[position...])) {
                return state(of: visible(event, start: tentativeStart, size: size))
            }
            return state(of: visible(held.event, start: held.eventStart, size: size))
        }

        guard let found = scan(from: url) else {
            tail = nil
            return nil
        }
        tail = nil
        if let committed = lineBreakEnd(url, size: found.size),
           found.event == nil || found.lineStart < committed {
            tail = Tail(inode: inode, created: created, committed: committed,
                        event: found.event, eventStart: found.lineStart)
        }
        return state(of: found.event)
    }

    private static func visible(_ event: Event?, start: UInt64, size: UInt64) -> Event? {
        let windowStart = size > horizonBytes ? size - horizonBytes : 0
        return windowStart == 0 || start > windowStart ? event : nil
    }

    private static func read(_ url: URL, from start: UInt64, to end: UInt64) -> Data? {
        guard let handle = try? FileHandle(forReadingFrom: url) else { return nil }
        defer { try? handle.close() }
        guard (try? handle.seek(toOffset: start)) != nil else { return nil }
        let wanted = Int(end - start)
        var data = Data()
        while data.count < wanted {
            guard let chunk = try? handle.read(upToCount: wanted - data.count), !chunk.isEmpty else { return nil }
            data.append(chunk)
        }
        return data
    }

    private static func lineBreakEnd(_ url: URL, size: UInt64) -> UInt64? {
        let span = min(size, 64 * 1024)
        guard let data = read(url, from: size - span, to: size) else { return nil }
        if let newline = data.lastIndex(of: UInt8(ascii: "\n")) {
            return size - span + UInt64(newline - data.startIndex) + 1
        }
        return size == span ? 0 : nil
    }
}
