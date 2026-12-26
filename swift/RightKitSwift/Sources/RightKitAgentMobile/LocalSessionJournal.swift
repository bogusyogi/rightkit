#if !os(watchOS)
import Foundation
import Observation

public struct JournalEvent: Decodable, Sendable, Equatable {
    public let sequence: UInt64
    public let nonce: String
    public let kind: JournalEventKind
}

public enum JournalEventKind: Decodable, Sendable, Equatable {
    case userMessage(preview: String)
    case protocolEvent(conduitSeq: Int64)
    case toolCall(toolName: String, ok: Bool)
    case credentialRefreshed(provider: String)
    case effectApplied(effectId: String)

    private enum CodingKeys: String, CodingKey {
        case kind, preview, conduitSeq, toolName, ok, provider, effectId
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        let kind = try container.decode(String.self, forKey: .kind)
        switch kind {
        case "userMessage":
            self = .userMessage(preview: try container.decode(String.self, forKey: .preview))
        case "protocolEvent":
            self = .protocolEvent(conduitSeq: try container.decode(Int64.self, forKey: .conduitSeq))
        case "toolCall":
            self = .toolCall(
                toolName: try container.decode(String.self, forKey: .toolName),
                ok: try container.decode(Bool.self, forKey: .ok)
            )
        case "credentialRefreshed":
            self = .credentialRefreshed(provider: try container.decode(String.self, forKey: .provider))
        case "effectApplied":
            self = .effectApplied(effectId: try container.decode(String.self, forKey: .effectId))
        default:
            throw DecodingError.dataCorruptedError(
                forKey: .kind, in: container, debugDescription: "unknown journal event kind '\(kind)'"
            )
        }
    }
}

@MainActor
@Observable
public final class LocalSessionJournal {
    public let sessionId: String
    private let storageDir: String
    private let engine: LocalAgentEngine
    public let pageSize: Int

    public private(set) var totalSequence: UInt64 = 0
    public private(set) var reachedStart: Bool = false

    private var pageCache: [UInt64: [JournalEvent]] = [:]
    private var oldestLoadedFloor: UInt64?

    private static func cursorDefaultsKey(_ sessionId: String) -> String {
        "LocalSessionJournal.cursor.\(sessionId)"
    }

    public init(sessionId: String, storageDir: String, engine: LocalAgentEngine, pageSize: Int = 50) {
        self.engine = engine
        self.sessionId = sessionId
        self.storageDir = storageDir
        self.pageSize = max(1, pageSize)
    }

    public func repairIfNeeded() {
        _ = withSessionCStrings { storageDirC, sessionIdC in
            engine.journalRepair(storageDirC, sessionIdC)
        }
    }

    public var savedCursor: Int64 {
        Int64(UserDefaults.standard.integer(forKey: Self.cursorDefaultsKey(sessionId)))
    }

    public func saveCursor(_ cursor: Int64) {
        UserDefaults.standard.set(Int(cursor), forKey: Self.cursorDefaultsKey(sessionId))
    }

    public func refreshTotalSequence() {
        let cursor = withSessionCStrings { storageDirC, sessionIdC in
            engine.journalCursor(storageDirC, sessionIdC)
        }
        totalSequence = cursor >= 0 ? UInt64(cursor) : 0
    }

    public func loadLatestPage() -> [JournalEvent] {
        pageCache.removeAll()
        oldestLoadedFloor = nil
        reachedStart = false
        refreshTotalSequence()
        guard totalSequence > 0 else {
            reachedStart = true
            return []
        }
        let floor = totalSequence > UInt64(pageSize) ? totalSequence - UInt64(pageSize) : 0
        oldestLoadedFloor = floor
        reachedStart = floor == 0
        return loadPage(floor: floor, ceiling: totalSequence)
    }

    public func loadOlderPage() -> [JournalEvent] {
        guard let floor = oldestLoadedFloor, floor > 0 else {
            reachedStart = true
            return []
        }
        let newFloor = floor > UInt64(pageSize) ? floor - UInt64(pageSize) : 0
        let page = loadPage(floor: newFloor, ceiling: floor)
        oldestLoadedFloor = newFloor
        reachedStart = newFloor == 0
        return page
    }

    private func loadPage(floor: UInt64, ceiling: UInt64) -> [JournalEvent] {
        if let cached = pageCache[floor] { return cached }
        let events = replayRange(after: floor, limit: ceiling - floor).filter { $0.sequence <= ceiling }
        pageCache[floor] = events
        return events
    }

    private func replayRange(after cursor: UInt64, limit: UInt64) -> [JournalEvent] {
        let json: String? = withSessionCStrings { storageDirC, sessionIdC in
            guard let raw = engine.journalReplayRange(storageDirC, sessionIdC, Int64(cursor), Int64(limit)) else {
                return nil
            }
            defer { engine.stringFree(raw) }
            return String(cString: raw)
        }
        guard let json, let data = json.data(using: .utf8) else { return [] }
        return (try? JSONDecoder().decode([JournalEvent].self, from: data)) ?? []
    }

    private func withSessionCStrings<T>(_ body: (UnsafePointer<CChar>?, UnsafePointer<CChar>?) -> T) -> T {
        storageDir.withCString { storageDirC in
            sessionId.withCString { sessionIdC in
                body(storageDirC, sessionIdC)
            }
        }
    }
}
#endif
