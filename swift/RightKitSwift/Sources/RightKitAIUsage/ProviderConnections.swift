import Foundation

/// Which gauges are connected: the user's list, the gauges already seen, and the per-model cells
/// switched off. Until a list is stored, the gauges that are on by default count as connected.
public struct RightKitProviderConnections: Equatable, Sendable {
    public struct Rules: Sendable {
        let isModelCell: @Sendable (String) -> Bool
        let isOnByDefault: @Sendable (String) -> Bool
        let firstList: Set<String>

        /// `firstList` is where the stored list starts when the user first switches a gauge.
        public init(isModelCell: @escaping @Sendable (String) -> Bool = { RightKitProviderConnections.isModelCell($0) },
                    isOnByDefault: @escaping @Sendable (String) -> Bool, firstList: Set<String>) {
            self.isModelCell = isModelCell
            self.isOnByDefault = isOnByDefault
            self.firstList = firstList
        }
    }

    /// Whether `id` names the cell of one model under a gauge, not a gauge of its own.
    public static func isModelCell(_ id: String) -> Bool { id.contains(":model:") }

    public private(set) var connected: Set<String>
    public private(set) var seen: Set<String>
    public private(set) var disabledModels: Set<String>
    /// Whether the user's list exists; without it the defaults decide.
    public private(set) var isStored: Bool

    public init(connected: Set<String>, seen: Set<String>, disabledModels: Set<String>, isStored: Bool) {
        self.connected = connected
        self.seen = seen
        self.disabledModels = disabledModels
        self.isStored = isStored
    }

    /// As read at launch. A stored list from before the seen list counts as seen; model cells belong in neither.
    public init(storedConnected: [String]?, storedSeen: [String], disabledModels: [String], rules: Rules) {
        let connected = Set(storedConnected ?? [])
        let seen = storedConnected != nil && storedSeen.isEmpty ? connected : Set(storedSeen)
        self.init(connected: connected.filter { !rules.isModelCell($0) }, seen: seen.filter { !rules.isModelCell($0) },
                  disabledModels: Set(disabledModels), isStored: storedConnected != nil)
    }

    public func isConnected(_ id: String, _ rules: Rules) -> Bool {
        if rules.isModelCell(id) { return !disabledModels.contains(id) }
        return isStored ? connected.contains(id) : rules.isOnByDefault(id)
    }

    public mutating func set(_ on: Bool, for id: String, _ rules: Rules) {
        if rules.isModelCell(id) {
            if on { disabledModels.remove(id) } else { disabledModels.insert(id) }
            return
        }
        if !isStored {
            connected = rules.firstList
            isStored = true
        }
        if on { connected.insert(id) } else { connected.remove(id) }
        seen.insert(id)
    }

    /// Takes in the gauges found now: one never seen before is connected when it is on by default.
    public mutating func reconcile(discovered ids: [String], _ rules: Rules) {
        let discovered = Set(ids.filter { !rules.isModelCell($0) })
        guard isStored else {
            connected = discovered.filter(rules.isOnByDefault)
            seen = discovered
            isStored = true
            return
        }
        connected = connected.filter { !rules.isModelCell($0) }
        seen = seen.filter { !rules.isModelCell($0) }
        connected.formUnion(discovered.subtracting(seen).filter(rules.isOnByDefault))
        seen.formUnion(discovered)
    }

    /// What a host has to save of these after a change, against what it holds; nil for what stays.
    public struct Writes: Equatable, Sendable {
        public let disabledModels: Set<String>?
        public let connected: Set<String>?
        public let seen: Set<String>?
    }

    /// `connectedIsStored` says a connected list is saved at all, `seenIsStored` that a seen list with
    /// something in it is. A seen list only worked out at launch has to be kept, or a gauge switched
    /// off comes back.
    public func writes(connected held: Set<String>, seen heldSeen: Set<String>, disabledModels heldModels: Set<String>,
                       connectedIsStored: Bool, seenIsStored: Bool) -> Writes {
        Writes(disabledModels: disabledModels == heldModels ? nil : disabledModels,
               connected: isStored && (connected != held || !connectedIsStored) ? connected : nil,
               seen: seen != heldSeen || !seenIsStored ? seen : nil)
    }

    /// Whether alerts are muted for `id` itself or for the provider it is a profile of.
    public static func isMuted(_ id: String, in muted: Set<String>, families: [String]) -> Bool {
        muted.contains(id)
            || RightKitUsageGaugeNames.family(of: id, in: families).map(muted.contains) == true
    }
}

/// The two usage limits a gauge changes colour at. The warning stays below the critical one.
public enum RightKitUsageLimits {
    private static let gap = 0.01
    /// The used fractions at which a gauge turns to watch and to critical until the person moves them.
    public static let defaultWarning = 0.70
    public static let defaultCritical = 0.90

    public static func warning(_ value: Double, below critical: Double) -> Double {
        min(max(value, gap), critical - gap)
    }

    public static func critical(_ value: Double, above warning: Double) -> Double {
        min(max(value, warning + gap), 1.0)
    }
}
