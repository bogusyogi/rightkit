import SwiftUI

extension ScrollViewProxy {
    /// Brings the view marked `id` to the bottom edge, at once when `animation` is nil.
    @MainActor
    public func scrollToBottom(_ id: some Hashable, animation: Animation?) {
        if let animation {
            withAnimation(animation) { scrollTo(id, anchor: .bottom) }
        } else {
            scrollTo(id, anchor: .bottom)
        }
    }
}

struct BottomDistance: Equatable, Sendable {
    var distance: CGFloat
    var contentHeight: CGFloat

    /// Whether `new` is within `limit` of the end, or nil when it differs from `old` because the content changed.
    static func isNear(_ new: Self, after old: Self, within limit: CGFloat) -> Bool? {
        abs(old.contentHeight - new.contentHeight) < 0.5 ? new.distance <= limit : nil
    }
}

@available(iOS 18.0, macOS 15.0, watchOS 11.0, *)
extension View {
    /// Reports when the end of the content comes within `distance` points, or leaves it, for any reason.
    public func onNearBottomChange(within distance: CGFloat, perform action: @escaping (Bool) -> Void) -> some View {
        onScrollGeometryChange(for: Bool.self) { geometry in
            geometry.visibleRect.maxY >= geometry.contentSize.height - distance
        } action: { _, near in
            action(near)
        }
    }

    /// Reports, as the reader scrolls, whether the end of the content and its bottom inset is within `distance`
    /// points. Content that grows or shrinks reports nothing, so a reader who was at the end still counts as there.
    public func onScrollNearBottom(within distance: CGFloat, perform action: @escaping (Bool) -> Void) -> some View {
        onScrollGeometryChange(for: BottomDistance.self) { geometry in
            BottomDistance(
                distance: geometry.contentSize.height + geometry.contentInsets.bottom - geometry.visibleRect.maxY,
                contentHeight: geometry.contentSize.height)
        } action: { old, new in
            if let near = BottomDistance.isNear(new, after: old, within: distance) { action(near) }
        }
    }
}
