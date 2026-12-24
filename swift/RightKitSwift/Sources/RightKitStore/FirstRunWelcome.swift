/// The first-run welcome sheet: who is shown it, and what closing it does.
public struct FirstRunWelcome: Equatable, Sendable {
    public var isPresented = false
    private var opensSetup = false

    public init() {}

    /// Shown to someone who has neither seen it nor added a provider.
    public mutating func presentIfNeeded(seen: Bool, hasProvider: Bool) {
        if !seen && !hasProvider { isPresented = true }
    }

    public mutating func present() {
        isPresented = true
    }

    /// Closes the sheet; setup opens after it has gone.
    public mutating func connect() {
        opensSetup = true
        isPresented = false
    }

    public mutating func explore() {
        isPresented = false
    }

    /// Call when the sheet has closed, however it closed: it counts as seen either way.
    public mutating func dismissed(markSeen: () -> Void, openSetup: () -> Void) {
        markSeen()
        if opensSetup {
            opensSetup = false
            openSetup()
        }
    }
}
