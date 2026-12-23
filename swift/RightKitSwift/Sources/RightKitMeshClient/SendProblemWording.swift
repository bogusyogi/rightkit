import Foundation

/// Why a send to a computer failed, in the host's words. Each closure takes the computer's name.
public struct SendProblemWording: Sendable {
    public typealias Sentence = @Sendable (_ computer: String) -> String

    public let cancelled: String
    public let unreachable: Sentence
    public let tooBigOverRelay: Sentence
    public let declined: Sentence
    public let askTimeout: Sentence
    public let denied: Sentence
    public let sendOff: Sentence
    public let unsupported: Sentence
    public let interrupted: String
    public let refused: Sentence
    public let writeFailed: Sentence
    public let phoneOff: Sentence
    public let busy: Sentence
    public let forbidden: Sentence
    public let notPaired: Sentence

    public init(
        cancelled: String, unreachable: @escaping Sentence, tooBigOverRelay: @escaping Sentence,
        declined: @escaping Sentence, askTimeout: @escaping Sentence, denied: @escaping Sentence,
        sendOff: @escaping Sentence, unsupported: @escaping Sentence, interrupted: String,
        refused: @escaping Sentence, writeFailed: @escaping Sentence, phoneOff: @escaping Sentence,
        busy: @escaping Sentence, forbidden: @escaping Sentence, notPaired: @escaping Sentence
    ) {
        self.cancelled = cancelled
        self.unreachable = unreachable
        self.tooBigOverRelay = tooBigOverRelay
        self.declined = declined
        self.askTimeout = askTimeout
        self.denied = denied
        self.sendOff = sendOff
        self.unsupported = unsupported
        self.interrupted = interrupted
        self.refused = refused
        self.writeFailed = writeFailed
        self.phoneOff = phoneOff
        self.busy = busy
        self.forbidden = forbidden
        self.notPaired = notPaired
    }

    /// `too_large` and codes not listed here keep the message the computer sent.
    public func sentence(for error: any Error, computer: String) -> String {
        if error is CancellationError { return cancelled }
        guard let chat = error as? ChatError else { return unreachable(computer) }
        switch chat.code {
        case "too_big_over_relay": return tooBigOverRelay(computer)
        case "too_large": return chat.message
        case "declined": return declined(computer)
        case "ask_timeout": return askTimeout(computer)
        case "denied": return denied(computer)
        case "send_off": return sendOff(computer)
        case "unsupported": return unsupported(computer)
        case "cancelled": return cancelled
        case "bad_offset", "incomplete": return interrupted
        case "refused": return refused(computer)
        case "write_failed": return writeFailed(computer)
        case "phone_off", "chat_off": return phoneOff(computer)
        case "busy": return busy(computer)
        case "forbidden": return forbidden(computer)
        case "not_paired": return notPaired(computer)
        default: return chat.message
        }
    }
}
