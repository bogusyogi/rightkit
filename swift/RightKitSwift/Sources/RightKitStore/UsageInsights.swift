import Combine
import Foundation

public protocol UsageInsightsItem {
    var id: UUID { get }
    var text: String { get }
    var createdAt: Date { get }
}

public enum UsageInsightsPeriod: String, CaseIterable, Identifiable, Sendable {
    case week
    case month
    case allTime

    public var id: String { rawValue }
}

public struct UsageInsightsSnapshot: Codable, Equatable, Sendable {
    public let weekStart: Date
    public let wordCount: Int
    public let transcriptCount: Int
    public let activeDays: Int
    public let longestTranscriptWordCount: Int
    public let modifiedAt: Date

    public init(weekStart: Date, wordCount: Int, transcriptCount: Int, activeDays: Int, longestTranscriptWordCount: Int, modifiedAt: Date) {
        self.weekStart = weekStart
        self.wordCount = wordCount
        self.transcriptCount = transcriptCount
        self.activeDays = activeDays
        self.longestTranscriptWordCount = longestTranscriptWordCount
        self.modifiedAt = modifiedAt
    }

    public static func empty(weekStart: Date, modifiedAt: Date) -> Self {
        Self(
            weekStart: weekStart,
            wordCount: 0,
            transcriptCount: 0,
            activeDays: 0,
            longestTranscriptWordCount: 0,
            modifiedAt: modifiedAt
        )
    }
}

/// Word and day counts over transcripts, caching the current ISO week in the host's defaults.
@MainActor
public final class UsageInsightsStore: ObservableObject {
    @Published public private(set) var snapshot: UsageInsightsSnapshot

    private let defaults: UserDefaults?
    private let calendar: Calendar
    private let storageKey: String

    public init(
        defaults: UserDefaults?,
        storageKey: String,
        calendar: Calendar? = nil,
        now: Date = Date()
    ) {
        let calendar = calendar ?? Self.makeCalendar()
        self.defaults = defaults
        self.calendar = calendar
        self.storageKey = storageKey
        let start = Self.weekStart(for: now, calendar: calendar)
        snapshot = .empty(weekStart: start, modifiedAt: now)
        let initialModifiedAt = snapshot.modifiedAt
        let storedData = defaults?.data(forKey: storageKey)
        let decode = Task.detached(priority: .utility) {
            storedData.flatMap {
                try? JSONDecoder().decode(UsageInsightsSnapshot.self, from: $0)
            }
        }
        let calendarForDecode = calendar
        Task { @MainActor [weak self] in
            let stored = await decode.value
            guard let self, self.snapshot.modifiedAt == initialModifiedAt else { return }
            if let stored,
               calendarForDecode.isDate(
                stored.weekStart,
                inSameDayAs: Self.weekStart(for: Date(), calendar: calendarForDecode)
               ) {
                self.snapshot = stored
            } else {
                self.persist()
            }
        }
    }

    public var wordsThisWeek: Int { snapshot.wordCount }

    public func snapshot<Item: UsageInsightsItem>(
        for period: UsageInsightsPeriod,
        from transcripts: [Item],
        now: Date = Date()
    ) -> UsageInsightsSnapshot {
        let start: Date
        let current: [Item]
        switch period {
        case .week:
            start = calendar.dateInterval(of: .weekOfYear, for: now)?.start ?? now
            current = transcripts.filter { $0.createdAt >= start && $0.createdAt <= now }
        case .month:
            start = calendar.dateInterval(of: .month, for: now)?.start ?? now
            current = transcripts.filter { $0.createdAt >= start && $0.createdAt <= now }
        case .allTime:
            start = transcripts.map(\.createdAt).min() ?? now
            current = transcripts
        }
        let dayKeys = Set(current.map { calendar.startOfDay(for: $0.createdAt) })
        let counts = current.map { wordCount(in: $0.text) }
        return UsageInsightsSnapshot(
            weekStart: start,
            wordCount: counts.reduce(0, +),
            transcriptCount: current.count,
            activeDays: dayKeys.count,
            longestTranscriptWordCount: counts.max() ?? 0,
            modifiedAt: now
        )
    }

    @Published public private(set) var periodSnapshots: [String: UsageInsightsSnapshot] = [:]

    public func refreshPeriods<Item: UsageInsightsItem>(from transcripts: [Item], now: Date = Date()) {
        let words = Dictionary(uniqueKeysWithValues: transcripts.map { ($0.id, wordCount(in: $0.text)) })
        let days = Dictionary(uniqueKeysWithValues: transcripts.map { ($0.id, calendar.startOfDay(for: $0.createdAt)) })
        var next: [String: UsageInsightsSnapshot] = [:]
        for period in UsageInsightsPeriod.allCases {
            let start: Date
            let current: [Item]
            switch period {
            case .week:
                start = calendar.dateInterval(of: .weekOfYear, for: now)?.start ?? now
                current = transcripts.filter { $0.createdAt >= start && $0.createdAt <= now }
            case .month:
                start = calendar.dateInterval(of: .month, for: now)?.start ?? now
                current = transcripts.filter { $0.createdAt >= start && $0.createdAt <= now }
            case .allTime:
                start = transcripts.map(\.createdAt).min() ?? now
                current = transcripts
            }
            let counts = current.map { words[$0.id] ?? 0 }
            next[period.rawValue] = UsageInsightsSnapshot(
                weekStart: start,
                wordCount: counts.reduce(0, +),
                transcriptCount: current.count,
                activeDays: Set(current.compactMap { days[$0.id] }).count,
                longestTranscriptWordCount: counts.max() ?? 0,
                modifiedAt: now
            )
        }
        guard next != periodSnapshots else { return }
        periodSnapshots = next
    }

    public func cachedSnapshot(for period: UsageInsightsPeriod, now: Date = Date()) -> UsageInsightsSnapshot {
        periodSnapshots[period.rawValue] ?? .empty(weekStart: now, modifiedAt: now)
    }

    public func refresh<Item: UsageInsightsItem>(from transcripts: [Item], now: Date = Date()) {
        let start = Self.weekStart(for: now, calendar: calendar)
        guard let interval = calendar.dateInterval(of: .weekOfYear, for: now) else { return }
        let current = transcripts.filter { interval.contains($0.createdAt) }
        let dayKeys = Set(current.map { calendar.startOfDay(for: $0.createdAt) })
        let counts = current.map { wordCount(in: $0.text) }
        let next = UsageInsightsSnapshot(
            weekStart: start,
            wordCount: counts.reduce(0, +),
            transcriptCount: current.count,
            activeDays: dayKeys.count,
            longestTranscriptWordCount: counts.max() ?? 0,
            modifiedAt: now
        )
        guard snapshot != next else { return }
        snapshot = next
        persist()
    }

    private func wordCount(in text: String) -> Int {
        text.split { $0.isWhitespace || $0.isNewline }.count
    }

    private func persist() {
        guard let data = try? JSONEncoder().encode(snapshot) else { return }
        defaults?.set(data, forKey: storageKey)
    }

    private static func makeCalendar() -> Calendar {
        var calendar = Calendar(identifier: .iso8601)
        calendar.locale = Locale(identifier: "en_US_POSIX")
        calendar.timeZone = TimeZone(secondsFromGMT: 0) ?? .gmt
        return calendar
    }

    private static func weekStart(for date: Date, calendar: Calendar) -> Date {
        calendar.dateInterval(of: .weekOfYear, for: date)?.start ?? date
    }
}
