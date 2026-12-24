import CoreGraphics

/// The size of a status or error capsule; the measured label and every number are the host's.
public enum RightKitPillStatusCapsule {
    /// The label plus `allowance` (icon, spacing, padding), held between the minimum and maximum width.
    public static func size(
        textWidth: CGFloat, allowance: CGFloat, minimumWidth: CGFloat,
        maximumWidth: CGFloat = .greatestFiniteMagnitude, height: CGFloat
    ) -> CGSize {
        CGSize(width: min(maximumWidth, max(minimumWidth, textWidth + allowance)), height: height)
    }
}
