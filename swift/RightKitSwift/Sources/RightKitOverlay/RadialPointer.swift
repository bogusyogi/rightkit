#if os(macOS)
import Foundation

/// What a pointer position means on a radial menu whose wedge `ringWedge` opens an arc of slots.
public struct RightKitRadialPointer: Sendable {
    public struct Hover: Equatable, Sendable {
        public var wedge: Int?
        public var ringOpen: Bool
        public var slot: Int?
        public var centre: Bool
    }

    public enum Tap: Equatable, Sendable {
        case slot(Int)
        case centre
        case wedge(Int)
        case nothing
    }

    public let geometry: RightKitRadialGeometry
    public let ring: RightKitRadialSlotRing
    public let ringWedge: Int?
    public let slotCount: Int

    public init(geometry: RightKitRadialGeometry, ring: RightKitRadialSlotRing, ringWedge: Int?, slotCount: Int) {
        self.geometry = geometry
        self.ring = ring
        self.ringWedge = ringWedge
        self.slotCount = slotCount
    }

    /// The ring opens over its wedge and stays open while the pointer crosses to a slot.
    public func hover(at point: CGPoint, ringOpen: Bool) -> Hover {
        let segment = geometry.segment(at: point)
        var result = Hover(wedge: segment, ringOpen: ringOpen, slot: nil, centre: geometry.isCentre(at: point))
        guard let ringWedge else { return result }
        let bearing = geometry.mid(ringWedge)
        let zone = ring.isInZone(point, count: slotCount, around: bearing, in: geometry)
        let slot = ringOpen ? ring.slot(at: point, count: slotCount, around: bearing, in: geometry) : nil
        let crossing = ringOpen && (zone || slot != nil)
        if segment == ringWedge {
            result.ringOpen = true
        } else if !crossing {
            result.ringOpen = false
        }
        result.slot = result.ringOpen ? slot : nil
        result.wedge = segment ?? (result.ringOpen && (zone || slot != nil) ? ringWedge : nil)
        return result
    }

    public func tap(at point: CGPoint, ringOpen: Bool) -> Tap {
        if ringOpen, let ringWedge,
           let slot = ring.slot(at: point, count: slotCount, around: geometry.mid(ringWedge), in: geometry) {
            return .slot(slot)
        }
        if geometry.isCentre(at: point) { return .centre }
        if let index = geometry.segment(at: point) { return .wedge(index) }
        return .nothing
    }

    /// `tap`, with a wedge that cannot be chosen answering nothing.
    public func tap(at point: CGPoint, ringOpen: Bool, isEnabled: (Int) -> Bool) -> Tap {
        let tap = tap(at: point, ringOpen: ringOpen)
        if case .wedge(let index) = tap, !isEnabled(index) { return .nothing }
        return tap
    }

    /// The hovered wedge to light: none while closing, out of range or unavailable.
    public static func lit(hovered: Int?, count: Int, closing: Bool, isEnabled: (Int) -> Bool) -> Int? {
        guard !closing, let hovered, (0..<count).contains(hovered), isEnabled(hovered) else { return nil }
        return hovered
    }

    /// What the centre describes: the hovered slot of an open ring before the lit wedge.
    public static func described(ringOpen: Bool, slot: Int?, slotCount: Int, lit: Int?) -> Tap {
        if ringOpen, let slot, (0..<slotCount).contains(slot) { return .slot(slot) }
        return lit.map(Tap.wedge) ?? .nothing
    }
}

public enum RightKitRadialItems {
    /// The items for `ids` in order: each id once, those with no item left out, `limit` at most.
    public static func pick<Item>(_ ids: [String], limit: Int = 8, item: (String) -> Item?) -> [Item] {
        var seen = Set<String>()
        var items: [Item] = []
        for id in ids where items.count < limit && seen.insert(id).inserted {
            if let found = item(id) { items.append(found) }
        }
        return items
    }
}

public enum RightKitRadialText {
    /// Breaks `text` at most once, at the last space that fits `width` characters on the first line.
    public static func wrappedOnce(_ text: String, width: Int) -> [String] {
        guard text.count > width else { return text.isEmpty ? [] : [text] }
        let head = text.prefix(width + 1)
        guard let space = head.lastIndex(of: " "), space != text.startIndex else { return [text] }
        return [String(text[..<space]), String(text[text.index(after: space)...])]
    }
}
#endif
