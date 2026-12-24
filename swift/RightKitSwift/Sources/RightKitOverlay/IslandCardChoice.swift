/// The one card an island draws: one that waits for an answer before a notice, a notice before the
/// card of what is hovered.
public enum RightKitIslandCardChoice<Update, Install, Notice, Hover> {
    case update(Update)
    case install(Install)
    case notice(Notice)
    case hover(Hover)

    /// Nothing while folded. A notice stands back while a cell is hovered.
    public static func pick(isOpen: Bool, update: Update?, install: Install?, notice: Notice?,
                            isHovering: Bool, hover: () -> Hover?) -> Self? {
        guard isOpen else { return nil }
        if let update { return .update(update) }
        if let install { return .install(install) }
        if let notice, !isHovering { return .notice(notice) }
        return hover().map { .hover($0) }
    }
}
