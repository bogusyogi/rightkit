#if !os(watchOS)
/// The reasoning effort levels the on-device runtime accepts; `auto` asks it for none.
/// The raw values are the runtime's words. The host names each level.
public enum LocalReasoningEffort: String, CaseIterable, Identifiable, Sendable {
    case auto
    case none
    case low
    case medium
    case high
    case xhigh

    public var id: String { rawValue }
}
#endif
