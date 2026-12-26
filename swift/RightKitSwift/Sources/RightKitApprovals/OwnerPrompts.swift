import Foundation

/// A setting's value as a system prompt sentence shows it.
public enum OwnerPromptValue {
    public static func text(_ value: Any?, on: String, off: String, unknown: String) -> String {
        if let list = value as? [String] { return "\u{201C}\(list.joined(separator: ", "))\u{201D}" }
        if let text = value as? String { return "\u{201C}\(text)\u{201D}" }
        if let flag = value as? Bool { return flag ? on : off }
        return unknown
    }
}

/// The sentences the system prompt shows for what a signing command asks for.
public struct OwnerSigningReasons: Sendable {
    public let bind: String
    public let device: String
    public let savePushKey: String
    public let removePushKey: String

    public init(bind: String, device: String, savePushKey: String, removePushKey: String) {
        self.bind = bind
        self.device = device
        self.savePushKey = savePushKey
        self.removePushKey = removePushKey
    }

    /// The sentence for a device operation.
    public func reason(op: String) -> String {
        if op.hasPrefix("push.key:") { return savePushKey }
        if op == "push.key.clear" { return removePushKey }
        return device
    }
}

#if os(macOS)
extension OwnerApprovalSigning {
    /// Answers a signing command: `bind` binds the owner key; anything else goes to `signed` with the
    /// sentence for its operation.
    @MainActor
    public static func answer(
        _ command: [String: Any], reasons: OwnerSigningReasons,
        signed: @MainActor (_ reason: String) async -> [String: String]
    ) async -> [String: String] {
        let op = command["op"] as? String ?? ""
        if op == "bind" { return await bindResult(command, reason: reasons.bind) }
        return await signed(reasons.reason(op: op))
    }
}
#endif
