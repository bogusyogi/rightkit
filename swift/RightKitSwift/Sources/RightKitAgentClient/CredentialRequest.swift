#if !os(watchOS)
import Foundation

public struct CredentialRequestState: Identifiable, Sendable {
    public enum Status: Sendable {
        case pending
        case submitting
        case resolved(supplied: Bool)
        case failed(String)
        case stale
    }

    public let id: String
    public var requestID: String { id }
    public let credentialLabel: String
    public let reason: String
    public var status: Status
    public private(set) var attempt = 0

    public init(id: String, credentialLabel: String, reason: String, status: Status = .pending) {
        self.id = id
        self.credentialLabel = credentialLabel
        self.reason = reason
        self.status = status
    }

    public var canSubmit: Bool {
        switch status {
        case .pending, .failed: return true
        case .submitting, .resolved, .stale: return false
        }
    }

    @discardableResult
    public mutating func beginSubmit() -> Bool {
        guard canSubmit else { return false }
        status = .submitting
        return true
    }

    /// The typed secret is cleared as it is taken; nil, and the input untouched, when nothing can be submitted.
    public mutating func supply(_ input: inout String) -> CredentialRequestAction? {
        guard beginSubmit() else { return nil }
        let secret = SecretString(input)
        input = ""
        return .supply(secret)
    }

    public mutating func decline(_ input: inout String) -> CredentialRequestAction? {
        guard beginSubmit() else { return nil }
        input = ""
        return .decline
    }

    @discardableResult
    public mutating func resolve(supplied: Bool) -> Bool {
        guard case .submitting = status else {
            guard case .pending = status else { return false }
            status = .resolved(supplied: supplied)
            return true
        }
        status = .resolved(supplied: supplied)
        return true
    }

    public mutating func fail(_ message: String, fallback: String = "Unable to submit credential") {
        if case .resolved = status { return }
        if case .stale = status { return }
        status = .failed(message.isEmpty ? fallback : message)
        attempt += 1
    }

    public mutating func markStale() {
        if case .resolved = status { return }
        status = .stale
    }
}

public struct SecretString: Sendable, CustomStringConvertible, CustomDebugStringConvertible {
    private let value: String

    public init(_ value: String) {
        self.value = value
    }

    public func expose() -> String { value }

    public var description: String { "<redacted>" }
    public var debugDescription: String { "SecretString(<redacted>)" }
}

public enum CredentialRequestAction: Sendable {
    case supply(SecretString)
    case decline
}

extension CredentialRequestState {
    /// A secret can be sent once anything at all is typed. It is not trimmed.
    public func canSupply(_ input: String) -> Bool { canSubmit && !input.isEmpty }
}
#endif
