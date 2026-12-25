/// Which card a send shows, and the progress it draws.
public enum SendCardRules {
    /// The shelf is shown alone only with no transfer, nothing to send to and something on it.
    public static func showsShelf(hasTransfer: Bool, hasRows: Bool, hasShelf: Bool) -> Bool {
        !hasTransfer && !hasRows && hasShelf
    }

    /// Progress is drawn only while a transfer is active, within 0...1.
    public static func shownProgress(isActive: Bool, fraction: Double?) -> Double? {
        isActive ? min(max(fraction ?? 0, 0), 1) : nil
    }
}
