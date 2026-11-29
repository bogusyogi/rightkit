import SwiftUI

/// Card entrance and exit: opacity, a slight scale and a short slide, driven by one animation each
/// way. With Reduce Motion on, the card appears and disappears without animation. The card stops
/// taking hits and is hidden from accessibility while it is not presented.
struct RightKitCardPresence: ViewModifier {
    let presented: Bool
    let animation: Animation
    let entranceScale: CGFloat
    let entranceOffset: CGFloat
    let anchor: UnitPoint
    @State private var shown = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    func body(content: Content) -> some View {
        let visible = reduceMotion ? presented : shown
        content
            .opacity(visible ? 1 : 0)
            .scaleEffect(visible ? 1 : entranceScale, anchor: anchor)
            .offset(y: visible ? 0 : entranceOffset)
            .allowsHitTesting(presented)
            .accessibilityHidden(!presented)
            .onAppear { present(presented) }
            .onChange(of: presented) { _, next in present(next) }
    }

    private func present(_ next: Bool) {
        if reduceMotion {
            shown = next
        } else {
            withAnimation(animation) { shown = next }
        }
    }
}

extension View {
    /// Presents the view as a card that enters and leaves with `animation`: it starts at
    /// `entranceScale` about `anchor` and `entranceOffset` points down, then settles. The host keeps
    /// its own spring, scale, offset and anchor.
    public func rightKitCardPresence(
        presented: Bool,
        animation: Animation,
        entranceScale: CGFloat,
        entranceOffset: CGFloat,
        anchor: UnitPoint
    ) -> some View {
        modifier(RightKitCardPresence(
            presented: presented,
            animation: animation,
            entranceScale: entranceScale,
            entranceOffset: entranceOffset,
            anchor: anchor
        ))
    }
}
