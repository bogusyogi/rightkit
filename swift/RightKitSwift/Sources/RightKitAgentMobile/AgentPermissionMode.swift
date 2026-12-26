#if !os(watchOS)
import Foundation

/// How much an agent may do without asking, by the names the engine uses.
public enum AgentPermissionMode: String, CaseIterable, Identifiable, Sendable {
    case plan
    case ask
    case acceptEdits
    case autoSafe
    case bypass

    /// What the engine uses when a session names no mode.
    public static let standard = AgentPermissionMode.acceptEdits

    public var id: String { rawValue }

    /// Destructive actions run without a question.
    public var isDangerous: Bool { self == .bypass }

    /// The mode a session was saved with. A name this version does not know asks before every change.
    public static func stored(_ name: String?) -> AgentPermissionMode {
        guard let name else { return standard }
        return AgentPermissionMode(rawValue: name) ?? .ask
    }
}
#endif
