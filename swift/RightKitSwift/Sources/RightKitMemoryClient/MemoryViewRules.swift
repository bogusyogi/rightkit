/// A choice on a memory under review, as the memory service words it.
public enum MemoryReviewChoice: Equatable, Sendable {
    case keep
    case correct
    case drop
    /// A word this client does not know.
    case other(String)

    public init(wire: String) {
        switch wire {
        case "keep": self = .keep
        case "correct": self = .correct
        case "drop": self = .drop
        default: self = .other(wire)
        }
    }

    public var wire: String {
        switch self {
        case .keep: return "keep"
        case .correct: return "correct"
        case .drop: return "drop"
        case .other(let word): return word
        }
    }
}

extension MemoryReviewItem {
    /// Nil while no choice is saved.
    public var choice: MemoryReviewChoice? { decision.map { MemoryReviewChoice(wire: $0.decision) } }
}

extension MemoryModel {
    public func decide(_ item: MemoryReviewItem, _ choice: MemoryReviewChoice, corrected: String? = nil) async {
        await decide(item, choice.wire, corrected: corrected)
    }
}

/// Whether the memory service can be used, as it words it.
public enum MemoryAvailabilityState: Equatable, Sendable {
    case ok
    case temporary
    case fault
    /// A word this client does not know.
    case other(String)

    public init(wire: String) {
        switch wire {
        case "ok": self = .ok
        case "temporary": self = .temporary
        case "fault": self = .fault
        default: self = .other(wire)
        }
    }
}

extension MemoryAvailability {
    public var kind: MemoryAvailabilityState { MemoryAvailabilityState(wire: state) }
}

extension MemorySyncLease {
    /// This computer holds the duty; in any other state another one does.
    public var holdsDuty: Bool { state == "holding" }
}

extension MemorySyncModel {
    /// The service answered that this computer has no sync key.
    public var needsKey: Bool { status?.keyEnrolled == false }
    public var canRequestKey: Bool { !busy && !device.isEmpty }
    public var canFinishKey: Bool { !busy && !typed.isEmpty }
    public var canApprove: Bool { !busy && !typed.isEmpty }
    public var canRevoke: Bool { !busy && !device.isEmpty }
}

/// The open conditions of a memory root. A missing count means its store was not read, not that none are open.
public enum MemoryOpenConditions: Equatable, Sendable {
    case open(Int)
    case unreadable(error: String?)

    public init(count: Double?, error: String?) {
        if let count {
            self = .open(Int(count))
        } else {
            self = .unreadable(error: error)
        }
    }
}

extension MemoryRoot {
    public var openConditions: MemoryOpenConditions {
        MemoryOpenConditions(count: conditions?.open, error: conditions?.error)
    }
}
