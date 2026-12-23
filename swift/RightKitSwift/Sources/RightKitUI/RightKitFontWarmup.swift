#if os(macOS)
import AppKit
import QuartzCore

/// Warms a bundled font's first draw once per instance, on a background queue.
@MainActor
public final class RightKitFontWarmup {
    private let fontName, sample: String
    private let size: CGFloat
    private let onPrepared: @Sendable (_ elapsedMilliseconds: Int) -> Void
    private var prepared = false

    public init(
        fontName: String, size: CGFloat, sample: String,
        onPrepared: @escaping @Sendable (Int) -> Void
    ) {
        self.fontName = fontName
        self.size = size
        self.sample = sample
        self.onPrepared = onPrepared
    }

    /// Does nothing, and may be called again, while the font is not registered yet.
    /// True when this call started the warm-up.
    @discardableResult
    public func prepare() -> Bool {
        guard !prepared, NSFont(name: fontName, size: size) != nil else { return false }
        prepared = true
        let started = CACurrentMediaTime()
        let (fontName, size, sample, onPrepared) = (fontName, size, sample, onPrepared)
        DispatchQueue.global(qos: .userInitiated).async {
            CoreTextWarmup.prime(fontName: fontName, size: size, sample: sample)
            onPrepared(Int((CACurrentMediaTime() - started) * 1000))
        }
        return true
    }
}
#endif
