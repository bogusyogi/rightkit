/// Whether a card offers a way to close it.
public enum CardClosing {
    /// A card that shows work under way and offers nothing to do about it stays up.
    public static func canClose(isWorking: Bool, hasAction: Bool) -> Bool {
        !isWorking || hasAction
    }
}
