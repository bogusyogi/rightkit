import Foundation

/// A size picked from presets, or set by hand.
public enum RightKitSizeChoice {
    /// A custom scale that is switched on replaces the preset's.
    public static func scale(preset: CGFloat, custom: Double, usesCustom: Bool) -> CGFloat {
        usesCustom ? CGFloat(custom) : preset
    }
}
