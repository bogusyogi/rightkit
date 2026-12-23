#if os(macOS)
/// Shapes for `RightKitPillViews.introIntensity`.
public enum RightKitPillIntro {
    /// Rises to 1 at `peak` and falls back to 0 at 1, smoothed at both ends.
    public static func peaked(progress: Double, peak: Double) -> Double {
        let progress = max(0, min(1, progress))
        let phase = progress < peak ? progress / peak : 1 - (progress - peak) / (1 - peak)
        return phase * phase * (3 - 2 * phase)
    }
}
#endif
