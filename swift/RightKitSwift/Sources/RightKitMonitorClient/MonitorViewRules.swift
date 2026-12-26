/// How a sorted process list reads. The host words it.
public enum MonOrderKind: Equatable, Sendable {
    case aToZ, zToA
    case newestFirst, oldestFirst
    case highestFirst, lowestFirst

    public init(sort: MonSortKey, dir: MonSortDir) {
        switch sort {
        case .name: self = dir == .asc ? .aToZ : .zToA
        case .started: self = dir == .desc ? .newestFirst : .oldestFirst
        default: self = dir == .desc ? .highestFirst : .lowestFirst
        }
    }
}

extension MonLevel {
    /// A pressure word that was not reported reads as ok.
    public static func reported(pressure: String?) -> MonLevel {
        pressure.map { MonLevel.pressure($0) } ?? .ok
    }
}

/// What the lines of one chart read: the range of all of them and each line's latest value.
public struct MonSeriesSummary: Equatable, Sendable {
    public let low: Double
    public let high: Double
    /// In the order of the lines; nil for a line with no value.
    public let latest: [Double?]

    /// Nil while no line has a value.
    public init?(_ lines: [[Double?]]) {
        let all = lines.flatMap { $0.compactMap { $0 } }
        guard let low = all.min(), let high = all.max() else { return nil }
        self.low = low
        self.high = high
        latest = lines.map { line in line.last(where: { $0 != nil }) ?? nil }
    }
}

/// The latest, lowest and highest of one series; all 0 when it is empty.
public struct MonSeriesRange: Equatable, Sendable {
    public let latest: Double
    public let low: Double
    public let high: Double

    public init(_ values: [Double]) {
        latest = values.last ?? 0
        low = values.min() ?? 0
        high = values.max() ?? 0
    }
}

/// The history of one process, ready to draw.
public struct MonProcHistory: Sendable {
    /// Fewer readings than this draw no line.
    public static let minimumReadings = 2

    public let cpu: [Double]
    public let memory: [Double]
    /// Nil until enough readings carry a disk rate.
    public let disk: [Double]?

    public init?(_ samples: [MonProcSample]) {
        guard samples.count >= Self.minimumReadings else { return nil }
        cpu = samples.map { $0.cpu }
        memory = samples.map { $0.memory }
        let rates = samples.compactMap { $0.disk }
        disk = rates.count >= Self.minimumReadings ? rates : nil
    }
}

extension MonitorModel {
    public var orderKind: MonOrderKind { MonOrderKind(sort: sort, dir: dir) }

    public var pressureLevel: MonLevel { MonLevel.reported(pressure: pressure) }
}

extension OverviewModel {
    /// One recent sample draws no sparkline.
    public var hasSparkline: Bool { recent.count > 1 }
}
