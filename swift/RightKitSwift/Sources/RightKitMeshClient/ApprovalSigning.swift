import Foundation

/// The phone's approval key as the clients here use it. The host owns the key, its labels and the words of its
/// failures.
public protocol ApprovalSigning: Sendable {
    var isEnrolled: Bool { get }
    /// Signs after the owner confirms, showing `reason` in the system prompt.
    func sign(_ message: Data, reason: String) async throws -> Data
    func publicKeyData() throws -> Data
    func keyID(of publicKey: Data) -> String
    /// The words for a failure of the key itself, or nil when the error is not one.
    func failureMessage(for error: any Error) -> String?
}

extension ApprovalSigning {
    /// What to tell the owner about `error`: the signer's words for a failure of the key, which carries none
    /// of its own, else the error's.
    public func words(for error: any Error) -> String { failureMessage(for: error) ?? error.localizedDescription }
}
