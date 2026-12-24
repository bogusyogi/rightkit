import Foundation

/// Where an inbox finding stands, from the state word the engine sends.
public enum InboxStanding: Sendable, Equatable {
    case open
    case snoozed
    case handled
    case dismissed
    case expired
    case other

    public init(_ state: String) {
        switch state {
        case "open": self = .open
        case "snoozed": self = .snoozed
        case "handled": self = .handled
        case "dismissed": self = .dismissed
        case "expired": self = .expired
        default: self = .other
        }
    }

    /// Still waiting on the owner: it can be acted on, snoozed or dismissed.
    public var live: Bool { self == .open || self == .snoozed }
}
