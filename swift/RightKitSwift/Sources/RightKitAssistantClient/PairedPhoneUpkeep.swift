#if os(iOS) || os(macOS)
import RightKitCredentials
import RightKitMeshClient
import RightKitNotifications
import SwiftUI

/// What a change of scene asks of a phone with paired computers, in order.
enum PhoneSceneStep: Equatable {
    case startLockClock
    case checkLock
    case reloadComputers
    case refreshAlerts

    static func steps(for phase: ScenePhase) -> [PhoneSceneStep] {
        switch phase {
        case .background: [.startLockClock]
        case .active: [.checkLock, .reloadComputers, .refreshAlerts]
        default: []
        }
    }
}

private struct PairedPhoneUpkeep<Client>: ViewModifier {
    let computers: ComputerList<Client>
    let lock: DeviceAppLock
    let push: PushRegistrar
    let notifier: ReplyNotifier
    let client: any AssistantMeshClient
    let bundleID: String
    let log: MeshEventSink
    let paths: (Peer) -> AsyncStream<ComputerPath>
    let noteNearby: @Sendable (_ found: [String: String]) async -> Bool
    let setUp: @MainActor () -> Void
    @Environment(\.scenePhase) private var phase

    /// The computers looked for and watched: all of them while the app is in front, none once it is not.
    private var watched: [String] { phase == .active ? computers.peers.map(\.id) : [] }

    func body(content: Content) -> some View {
        content
            .task { await computers.start(setUp: setUp) }
            .task(id: computers.peers.map(\.id)) { await computers.followPaths(paths) }
            .task(id: watched) {
                guard !watched.isEmpty else { return }
                await computers.findNearby(log: log, note: noteNearby)
            }
            .task(id: watched) { await computers.watchReplies(watched, notifier: notifier) }
            .task { await push.refreshStatus() }
            .task(id: push.handOffKey(for: computers.peers)) {
                await push.handOff(peers: computers.peers, client: client, bundleID: bundleID)
            }
            .task(id: phase == .active) {
                guard phase == .active else { return }
                await computers.keepCircleSynced()
            }
            .onChange(of: phase) { _, now in
                for step in PhoneSceneStep.steps(for: now) { take(step) }
            }
    }

    private func take(_ step: PhoneSceneStep) {
        switch step {
        case .startLockClock: lock.didEnterBackground()
        case .checkLock: lock.didBecomeActive()
        case .reloadComputers: Task { await computers.reload() }
        case .refreshAlerts: Task { await push.refreshStatus() }
        }
    }
}

extension View {
    /// Keeps a phone and its paired computers current for as long as this view is up. The list is read and the
    /// circle synced at once (`setUp` runs if a computer is already paired), paths are followed and the push
    /// token handed on. Only while the app is in front are computers looked for nearby, replies watched and the
    /// circle synced again. Leaving the app starts the lock's clock; coming back checks the lock, then reads
    /// the computers and the alert permission again.
    @MainActor
    public func pairedPhoneUpkeep<Client>(
        computers: ComputerList<Client>, lock: DeviceAppLock, push: PushRegistrar, notifier: ReplyNotifier,
        client: any AssistantMeshClient, bundleID: String, log: @escaping MeshEventSink,
        paths: @escaping (Peer) -> AsyncStream<ComputerPath>,
        noteNearby: @escaping @Sendable (_ found: [String: String]) async -> Bool,
        setUp: @escaping @MainActor () -> Void
    ) -> some View {
        modifier(PairedPhoneUpkeep(
            computers: computers, lock: lock, push: push, notifier: notifier, client: client, bundleID: bundleID,
            log: log, paths: paths, noteNearby: noteNearby, setUp: setUp))
    }
}
#endif
