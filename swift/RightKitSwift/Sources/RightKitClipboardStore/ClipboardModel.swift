#if os(macOS)
import Foundation

public enum ClipJSON: Equatable, Sendable {
    case null
    case bool(Bool)
    case number(Double)
    case string(String)
    case array([ClipJSON])
    case object([String: ClipJSON])
}

public enum ClipKind: String, CaseIterable, Sendable {
    case text, link, colour, code, file, image, rich
}

public enum ClipLane: String, Sendable {
    case main, screenshot
}

public struct ClipSourceApp: Identifiable, Equatable, Hashable, Sendable {
    public var id: String
    public var name: String

    public init(
        id: String,
        name: String
    ) {
        self.id = id
        self.name = name
    }
}

public struct ClipMeta: Equatable, Sendable {
    public var chars: Int?
    public var lines: Int?
    public var language: String?
    public var host: String?
    public var scheme: String?
    public var hex: String?
    public var original: String?
    public var count: Int?
    public var names: [String]?
    public var anyMissing: Bool?
    public var width: Int?
    public var height: Int?
    public var format: String?
    public var screenshot: Bool?
    public var stackId: String?
    public var laneLocked: Bool?
    public var hasHtml: Bool?
    public var hasRtf: Bool?
    public var extra: [String: ClipJSON] = [:]

    public init(
        chars: Int? = nil,
        lines: Int? = nil,
        language: String? = nil,
        host: String? = nil,
        scheme: String? = nil,
        hex: String? = nil,
        original: String? = nil,
        count: Int? = nil,
        names: [String]? = nil,
        anyMissing: Bool? = nil,
        width: Int? = nil,
        height: Int? = nil,
        format: String? = nil,
        screenshot: Bool? = nil,
        stackId: String? = nil,
        laneLocked: Bool? = nil,
        hasHtml: Bool? = nil,
        hasRtf: Bool? = nil,
        extra: [String: ClipJSON] = [:]
    ) {
        self.chars = chars
        self.lines = lines
        self.language = language
        self.host = host
        self.scheme = scheme
        self.hex = hex
        self.original = original
        self.count = count
        self.names = names
        self.anyMissing = anyMissing
        self.width = width
        self.height = height
        self.format = format
        self.screenshot = screenshot
        self.stackId = stackId
        self.laneLocked = laneLocked
        self.hasHtml = hasHtml
        self.hasRtf = hasRtf
        self.extra = extra
    }
}

public struct ClipItem: Identifiable, Equatable, Sendable {
    public var id: String
    public var kind: ClipKind
    public var preview: String
    public var title: String?
    public var sourceApp: ClipSourceApp?
    public var createdAt: Double
    public var lastUsedAt: Double
    public var useCount: Int = 0
    public var pinned: Bool = false
    public var boards: [String] = []
    public var size: Int = 0
    public var digest: String = ""
    public var lane: ClipLane = .main
    public var meta = ClipMeta()
    public var concealed: Bool = false
    public var extra: [String: ClipJSON] = [:]

    public init(
        id: String,
        kind: ClipKind,
        preview: String,
        title: String? = nil,
        sourceApp: ClipSourceApp? = nil,
        createdAt: Double,
        lastUsedAt: Double,
        useCount: Int = 0,
        pinned: Bool = false,
        boards: [String] = [],
        size: Int = 0,
        digest: String = "",
        lane: ClipLane = .main,
        meta: ClipMeta = ClipMeta(),
        concealed: Bool = false,
        extra: [String: ClipJSON] = [:]
    ) {
        self.id = id
        self.kind = kind
        self.preview = preview
        self.title = title
        self.sourceApp = sourceApp
        self.createdAt = createdAt
        self.lastUsedAt = lastUsedAt
        self.useCount = useCount
        self.pinned = pinned
        self.boards = boards
        self.size = size
        self.digest = digest
        self.lane = lane
        self.meta = meta
        self.concealed = concealed
        self.extra = extra
    }

    public var firstLine: String {
        let line = preview.split(whereSeparator: { $0.isNewline }).first.map(String.init) ?? ""
        return String(line.trimmingCharacters(in: .whitespaces).prefix(120))
    }

    public var isProtected: Bool { pinned || !boards.isEmpty }

    /// The first line cut to `limit` characters, or `name` for an item with no text.
    public func hint(orNamed name: String, limit: Int = 40) -> String {
        String((firstLine.isEmpty ? name : firstLine).prefix(limit))
    }

    /// The items a quick picker offers: of the main history, none concealed, pinned ones first.
    public static func quickPicks(from items: [ClipItem], limit: Int) -> [ClipItem] {
        let usable = items.filter { !$0.concealed && $0.lane == .main }
        return Array((usable.filter(\.pinned) + usable.filter { !$0.pinned }).prefix(limit))
    }
}

public struct ClipBoard: Identifiable, Equatable, Sendable {
    public var id: String
    public var name: String
    public var colour: String
    public var order: Int
    public var itemOrder: [String] = []
    public var createdAt: Double
    public var extra: [String: ClipJSON] = [:]

    public init(
        id: String,
        name: String,
        colour: String,
        order: Int,
        itemOrder: [String] = [],
        createdAt: Double,
        extra: [String: ClipJSON] = [:]
    ) {
        self.id = id
        self.name = name
        self.colour = colour
        self.order = order
        self.itemOrder = itemOrder
        self.createdAt = createdAt
        self.extra = extra
    }
}

public enum ClipLoadState: Equatable, Sendable {
    case ok
    case newer
    case unreadable
    case lockedElsewhere
}

public struct ClipPart: Sendable {
    public var ext: String
    public var data: Data

    public init(
        ext: String,
        data: Data
    ) {
        self.ext = ext
        self.data = data
    }
}

public struct ClipPrepared: Sendable {
    public var kind: ClipKind
    public var preview: String
    public var meta: ClipMeta
    public var digest: String
    public var payload: [ClipPart]
    public var size: Int
    public var source: ClipSourceApp?
    public var at: Double
    public var forceScreenshot: Bool

    public init(
        kind: ClipKind,
        preview: String,
        meta: ClipMeta,
        digest: String,
        payload: [ClipPart],
        size: Int,
        source: ClipSourceApp? = nil,
        at: Double,
        forceScreenshot: Bool
    ) {
        self.kind = kind
        self.preview = preview
        self.meta = meta
        self.digest = digest
        self.payload = payload
        self.size = size
        self.source = source
        self.at = at
        self.forceScreenshot = forceScreenshot
    }
}

public enum ClipDateFilter: Equatable, Sendable {
    case any, today, yesterday, last7, last30
    case range(from: Date, to: Date)
}

public struct ClipFilters: Equatable, Sendable {
    public var kinds: Set<ClipKind> = []
    public var apps: Set<String> = []
    public var appTerms: [String] = []
    public var date: ClipDateFilter = .any
    public var board: String?
    public var boardTerms: [String] = []
    public var pinnedOnly = false
    public var before: Date?
    public var after: Date?
    public var stackId: String?

    public init() {}

    public var isEmpty: Bool {
        kinds.isEmpty && apps.isEmpty && appTerms.isEmpty && date == .any && boardTerms.isEmpty
            && !pinnedOnly && before == nil && after == nil && stackId == nil
    }
}

public struct ClipQuery: Equatable, Sendable {
    public var terms: [String]
    public var chips: [String]
    public var filters: ClipFilters

    public init(terms: [String], chips: [String], filters: ClipFilters) {
        self.terms = terms
        self.chips = chips
        self.filters = filters
    }
}

public enum ClipClearScope: Sendable {
    case all, lastHour, olderThanDay
}
#endif
