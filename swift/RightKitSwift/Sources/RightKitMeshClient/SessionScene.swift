#if canImport(SwiftUI)
import SwiftUI

extension ScenePhase {
    /// Only an app in front reads another computer's screen or keeps what was typed for it.
    var isInFront: Bool { self == .active }
}

private struct BrowserSessionScene<Picture>: ViewModifier {
    let live: BrowserLive<Picture>
    let refreshed: @MainActor () async -> Void
    @Environment(\.scenePhase) private var phase

    func body(content: Content) -> some View {
        content
            .task(id: phase) { if phase.isInFront { await live.poll(refreshed: refreshed) } }
            .onChange(of: phase) { _, now in live.sceneChanged(active: now.isInFront) }
            .onDisappear { live.sceneChanged(active: false) }
    }
}

private struct SpotSessionScene<Picture>: ViewModifier {
    let session: SpotSession<Picture>
    let ended: @MainActor () async -> Void
    let over: @MainActor () -> Void
    @Environment(\.scenePhase) private var phase

    func body(content: Content) -> some View {
        content
            .task(id: phase) {
                guard phase.isInFront else { return }
                if await session.poll(ended: ended) { over() }
            }
            .onChange(of: phase) { _, now in session.sceneChanged(active: now.isInFront) }
    }
}

extension View {
    /// Reads the session's frames only while the app is in front, and drops typed text when the app or the
    /// view goes away.
    @MainActor
    public func followsSession<Picture>(
        _ live: BrowserLive<Picture>, refreshed: @escaping @MainActor () async -> Void
    ) -> some View {
        modifier(BrowserSessionScene(live: live, refreshed: refreshed))
    }

    /// Reads the takeover's pictures only while the app is in front, and drops typed text when it is not.
    /// `over` runs once the takeover has ended on the computer.
    @MainActor
    public func followsSession<Picture>(
        _ session: SpotSession<Picture>, ended: @escaping @MainActor () async -> Void,
        over: @escaping @MainActor () -> Void
    ) -> some View {
        modifier(SpotSessionScene(session: session, ended: ended, over: over))
    }
}
#endif
