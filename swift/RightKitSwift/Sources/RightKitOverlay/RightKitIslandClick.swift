/// What a press on an island that opens does, in the order the answers are tried.
public enum RightKitIslandClick<Cell, Focus> {
    case minimize
    case permissions
    case settings
    /// A session asked to be brought forward.
    case focus(Focus)
    /// Inside an open card, which answers its own presses.
    case ignore
    case open
    case cell(Cell)
    /// The body, beside every cell.
    case body
    case nothing

    /// The questions are asked only as far as the answer, since `focus` hands its session over once.
    public static func route(
        isExpanded: Bool, permissionsPending: Bool, inBody: Bool,
        onMinimizeButton: () -> Bool, onHandle: () -> Bool, focus: () -> Focus?,
        inCard: () -> Bool, cell: () -> Cell?
    ) -> Self {
        if isExpanded, onMinimizeButton() { return .minimize }
        if permissionsPending, inBody || (isExpanded && onHandle()) { return .permissions }
        if isExpanded, onHandle() { return .settings }
        if let held = focus() { return .focus(held) }
        if isExpanded, inCard() { return .ignore }
        guard isExpanded else { return .open }
        guard inBody else { return .nothing }
        if let hit = cell() { return .cell(hit) }
        return .body
    }
}
