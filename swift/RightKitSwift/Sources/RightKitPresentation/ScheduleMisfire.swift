/// What a schedule does about a run it missed, as the engine names it.
public enum ScheduleMisfire: String, Sendable, CaseIterable {
    case skip, coalesce
    case catchUp = "catch_up"
}
