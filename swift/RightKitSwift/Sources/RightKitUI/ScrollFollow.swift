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

/// When a conversation scrolls to its end.
enum ConversationEnd {
    static func followsTurns(previousCount: Int, atEnd: Bool) -> Bool { atEnd || previousCount == 0 }
    static func followsReply(underWay: Bool, atEnd: Bool) -> Bool { underWay && atEnd }
}

@available(iOS 18.0, macOS 15.0, watchOS 11.0, *)
extension View {
    /// Keeps the end in view as `changes` changes, while the reader is there. `atEnd` follows their scrolling;
    /// the host sets it when the reader sends.
    public func followsNewContent(
        _ proxy: ScrollViewProxy, to end: some Hashable, changes: some Equatable, atEnd: Binding<Bool>,
        within distance: CGFloat, animation: Animation?
    ) -> some View {
        onScrollNearBottom(within: distance) { atEnd.wrappedValue = $0 }
            .onChange(of: changes) { _, _ in
                guard atEnd.wrappedValue else { return }
                proxy.scrollToBottom(end, animation: animation)
            }
    }

    /// A conversation: the reader's own send always brings the end into view and the first turns do; later
    /// turns and a reply getting under way do while the reader is there.
    public func followsConversation(
        _ proxy: ScrollViewProxy, to end: some Hashable, sent: Int, turns: Int, replying: Bool,
        within distance: CGFloat, animation: Animation?
    ) -> some View {
        modifier(ConversationFollow(
            proxy: proxy, end: end, sent: sent, turns: turns, replying: replying, distance: distance,
            animation: animation))
    }
}

@available(iOS 18.0, macOS 15.0, watchOS 11.0, *)
private struct ConversationFollow<End: Hashable>: ViewModifier {
    let proxy: ScrollViewProxy
    let end: End
    let sent: Int
    let turns: Int
    let replying: Bool
    let distance: CGFloat
    let animation: Animation?
    @State private var atEnd = true

    func body(content: Content) -> some View {
        content
            .onNearBottomChange(within: distance) { atEnd = $0 }
            .onChange(of: sent) { show() }
            .onChange(of: turns) { previous, _ in
                if ConversationEnd.followsTurns(previousCount: previous, atEnd: atEnd) { show() }
            }
            .onChange(of: replying) { _, underWay in
                if ConversationEnd.followsReply(underWay: underWay, atEnd: atEnd) { show() }
            }
    }

    private func show() { proxy.scrollToBottom(end, animation: animation) }
}
