import Foundation

/// A row of equal cells along a bar, measured from the bar's start.
public enum RightKitCellRun {
    public static func length(count: Int, cell: CGFloat, spacing: CGFloat,
                              padStart: CGFloat, padEnd: CGFloat) -> CGFloat {
        guard count > 0 else { return padStart + padEnd }
        return padStart + CGFloat(count) * cell + CGFloat(count - 1) * spacing + padEnd
    }

    /// The centre of the mark `diameter` across at the start of cell `index`; the first cell starts at `lead`.
    public static func centre(of index: Int, lead: CGFloat, diameter: CGFloat,
                              cell: CGFloat, spacing: CGFloat) -> CGFloat {
        lead + diameter / 2 + CGFloat(index) * (cell + spacing)
    }

    /// `preferred`, closed up as far as needed for `count` cells to fit in `available`. `packed` is the
    /// run's length with no spacing.
    public static func fittedSpacing(preferred: CGFloat, count: Int, packed: CGFloat,
                                     available: CGFloat) -> CGFloat {
        guard count > 1 else { return preferred }
        return min(preferred, max(0, (available - packed) / CGFloat(count - 1)))
    }

    /// The cell nearest `along`, when `along` is within `reach` of the run's ends. A tie goes to the first.
    public static func nearest(to along: CGFloat, centres: [CGFloat], reach: CGFloat) -> Int? {
        guard let first = centres.first, let last = centres.last,
              along >= first - reach, along <= last + reach else { return nil }
        var best: Int?
        var nearest = CGFloat.greatestFiniteMagnitude
        for (index, centre) in centres.enumerated() {
            let distance = abs(along - centre)
            if distance < nearest {
                nearest = distance
                best = index
            }
        }
        return best
    }

    /// The centre nearest `centre` at which something `length` long stays inside `range`; the range's
    /// middle when it is longer than the range.
    public static func clampedCentre(_ centre: CGFloat, length: CGFloat,
                                     within range: ClosedRange<CGFloat>?) -> CGFloat {
        guard let range else { return centre }
        let lower = range.lowerBound + length / 2
        let upper = range.upperBound - length / 2
        guard lower <= upper else { return (range.lowerBound + range.upperBound) / 2 }
        return min(max(centre, lower), upper)
    }

    /// Where the cell at `index` of `old` is in `new`; nil when it is gone or there was none.
    public static func followed<Cell, ID: Equatable>(_ index: Int?, from old: [Cell], to new: [Cell],
                                                     id: (Cell) -> ID) -> Int? {
        guard let index, old.indices.contains(index) else { return nil }
        let held = id(old[index])
        return new.firstIndex { id($0) == held }
    }
}

/// Hit tests on a bar, in positions along its edge and in from it.
public enum RightKitBarHits {
    /// The strip at one end of the bar: the bar's depth, from the end cell's far side to `reach` past
    /// that end. `length` is the bar's length, read for the trailing end only.
    public static func isInEndZone(along: CGFloat, across: CGFloat, depth: CGFloat,
                                   cell: CGFloat, cellRadius: CGFloat, length: CGFloat,
                                   reach: CGFloat, trailing: Bool) -> Bool {
        guard across >= 0, across <= depth else { return false }
        if trailing {
            return along >= cell - cellRadius && along <= length + reach
        }
        return along <= cell + cellRadius && along >= -reach
    }

    public static func isInDisc(along: CGFloat, across: CGFloat, centre: CGPoint, radius: CGFloat) -> Bool {
        hypot(along - centre.x, across - centre.y) <= radius
    }

    /// A round button `offset` out from an end cell, halfway across the bar.
    public static func buttonPoint(beside cell: CGFloat, offset: CGFloat, depth: CGFloat,
                                   trailing: Bool) -> CGPoint {
        CGPoint(x: cell + (trailing ? 1 : -1) * offset, y: depth / 2)
    }

    /// On the button, but not on the part of it that lies over the cell.
    public static func isOnButton(along: CGFloat, across: CGFloat, button: CGPoint, radius: CGFloat,
                                  cell: CGFloat, cellRadius: CGFloat) -> Bool {
        isInDisc(along: along, across: across, centre: button, radius: radius)
            && !isInDisc(along: along, across: across, centre: CGPoint(x: cell, y: button.y), radius: cellRadius)
    }
}

/// How many of something fit a budget.
public enum RightKitBudgetFit {
    /// The largest count from 1 up to `ceiling` whose `height` stays within `budget`, stopping at the
    /// first that does not; 0 when none does.
    public static func largest(upTo ceiling: Int, within budget: CGFloat, height: (Int) -> CGFloat) -> Int {
        var fits = 0
        guard ceiling > 0 else { return fits }
        for count in 1...ceiling {
            guard height(count) <= budget else { break }
            fits = count
        }
        return fits
    }
}

/// Values computed once per key and dropped together when the stamp they were computed under changes.
public struct RightKitStampedCache<Stamp: Equatable, Key: Hashable, Value> {
    private var stamp: Stamp?
    private var values: [Key: Value] = [:]

    public init() {}

    public mutating func value(for key: Key, stamp current: Stamp) -> Value? {
        if stamp != current {
            stamp = current
            values.removeAll(keepingCapacity: true)
        }
        return values[key]
    }

    public mutating func store(_ value: Value, for key: Key) {
        values[key] = value
    }
}
