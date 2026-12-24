import Foundation

/// Why a computer refused an assistant call, for the codes that need their own words.
public enum AssistantRefusal: CaseIterable, Sendable, Equatable {
    case questionsOff
    case askQueueFull
    case inboxOff
    case notYours
    case phonesOff
    case actingOff
    case approvalsOff
    case unknownDevice
    case keyNotEnrolled

    public init?(code: String) {
        switch code {
        case "agent_off": self = .questionsOff
        case "ask_queue_full": self = .askQueueFull
        case "assistant_google_off", "remote_off": self = .inboxOff
        case "forbidden": self = .notYours
        case "phone_off": self = .phonesOff
        case "agent_actions_off": self = .actingOff
        case "denied": self = .approvalsOff
        case "unknown_device": self = .unknownDevice
        case "key_not_enrolled": self = .keyNotEnrolled
        default: return nil
        }
    }
}

/// What a computer did with a profile answer.
public enum ProfileAnswerOutcome: Sendable, Equatable {
    case reconfirmed
    case changed
    case saved

    public init(word: String) {
        switch word {
        case "reconfirmed": self = .reconfirmed
        case "changed": self = .changed
        default: self = .saved
        }
    }
}

/// The rules of a typed profile answer.
enum ProfileAnswerRules {
    static func typed(_ text: String) -> String { text.trimmingCharacters(in: .whitespacesAndNewlines) }

    static func canAnswer(_ text: String, saving: Bool) -> Bool { !typed(text).isEmpty && !saving }

    /// The part of a saved value the host shows back.
    static func shown(_ typed: String) -> String { String(typed.prefix(200)) }
}

/// What a schedule does with the runs it missed.
public enum MisfirePolicy: Sendable, Equatable {
    case skip
    case coalesce
    case catchUp

    public init?(word: String) {
        switch word {
        case "skip": self = .skip
        case "coalesce": self = .coalesce
        case "catch_up": self = .catchUp
        default: return nil
        }
    }
}
