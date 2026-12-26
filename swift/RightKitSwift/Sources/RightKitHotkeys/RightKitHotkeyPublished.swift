#if os(macOS)
extension RightKitHotkeyText {
    /// One typed key as a settings page in another process reads it: the canonical text and its menu glyphs,
    /// both empty when the text cannot be read, and what is wrong with it.
    public static func published(_ text: String, options: Options, problem: String) -> [String: String] {
        let parsed = parse(text, options: options)
        return ["shortcut": parsed?.canonicalText ?? "", "display": parsed?.symbolText ?? "", "error": problem]
    }
}
#endif
