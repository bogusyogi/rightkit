import Foundation

extension ComputerFeed {
    /// Reads what waits for the owner every 4 seconds until cancelled.
    public func watchAdmin(client: any ComputerClient, locked: @MainActor () -> Bool) async {
        while !Task.isCancelled {
            if !locked() { await refreshAdmin(client: client) }
            do { try await Task.sleep(for: .seconds(4)) } catch { return }
        }
    }

    /// Keeps one open computer current every 4 seconds until cancelled. `renewLease` runs only for a
    /// reachable computer with a desktop.
    public func watch(
        client: any ComputerClient, locked: @MainActor () -> Bool, renewLease: @MainActor () async -> Void
    ) async {
        while !Task.isCancelled {
            if !path.mayReach { await refresh(client: client) }
            if path.mayReach {
                if peer.platform.hasDesktopSections {
                    await renewLease()
                }
                await refreshAdmin(client: client)
                await refreshBrowser(client: client)
                if peer.platform.hasDesktopSections { await refreshSpot(client: client) }
                await pickUpReceived(client: client, locked: locked)
            }
            try? await Task.sleep(for: .seconds(4))
        }
    }

    /// Takes what the computer sent, unless the app is locked.
    public func pickUpReceived(client: any ComputerClient, locked: @MainActor () -> Bool) async {
        if !locked() { await refreshReceived(client: client) }
    }

    /// The owner's pull to refresh: the chats, then what the computer sent.
    public func pullToRefresh(client: any ComputerClient, locked: @MainActor () -> Bool) async {
        await refresh(client: client)
        await pickUpReceived(client: client, locked: locked)
    }

    /// The line under the chat list: when the list is from, or why it could not be read.
    public func chatsNote(lastKnown: (Date) -> String) -> String? {
        guard !chats.isEmpty else { return nil }
        if !path.mayReach, let updatedAt { return lastKnown(updatedAt) }
        return failure
    }

    /// Why the chat list is empty.
    public enum EmptyChats: Equatable, Sendable {
        case loading
        case failed(String)
        case offline
        case noChats
    }

    public var emptyChats: EmptyChats {
        if loading && updatedAt == nil { return .loading }
        if let failure { return .failed(failure) }
        if !path.mayReach { return .offline }
        return .noChats
    }
}

extension ComputerList {
    /// The first read of the list, then of the circle. `setUp` runs when a computer is already paired, so
    /// first-run setup counts as done.
    public func start(setUp: @MainActor () -> Void) async {
        await reload()
        await syncCircle()
        if isSetUp { setUp() }
    }

    /// Looks for a takeover on every reachable desktop every 5 seconds until cancelled.
    public func watchSpots(client: any ComputerClient, locked: @MainActor () -> Bool) async {
        while !Task.isCancelled {
            if !locked() {
                for peer in orderedPeers where peer.platform.hasDesktopSections {
                    guard let feed = feeds[peer.id], feed.path.mayReach else { continue }
                    await feed.refreshSpot(client: client)
                }
            }
            do { try await Task.sleep(for: .seconds(5)) } catch { return }
        }
    }

    /// Syncs the circle every 600 seconds until cancelled. The first sync comes after the first wait.
    public func keepCircleSynced() async {
        while !Task.isCancelled {
            try? await Task.sleep(for: .seconds(600))
            if Task.isCancelled { return }
            await syncCircle()
        }
    }

    /// Follows the computers on the local network until cancelled. `note` hands their addresses to the
    /// connection; when it took any, the circle is synced.
    public func findNearby(
        log: @escaping MeshEventSink,
        note: @escaping @Sendable (_ found: [String: String]) async -> Bool
    ) async {
        await NearbyComputers.follow(log: log) { found in
            if await note(found) { await self.syncCircle() }
        }
    }

    /// Follows the path to every paired computer until cancelled, syncing the circle each time one comes up.
    public func followPaths(_ paths: (Peer) -> AsyncStream<ComputerPath>) async {
        let watched = peers.compactMap { peer in
            feeds[peer.id].map { (feed: $0, paths: paths(peer)) }
        }
        await ComputerFeed.follow(watched) { await self.syncCircle() }
    }

    /// The chosen tab, or `home` once its computer is no longer paired.
    public func tab(_ chosen: String, home: String) -> String {
        chosen == home || peers.contains { $0.id == chosen } ? chosen : home
    }

    /// The chat a tapped notification opens, taken once its computer is in the list. A chat the computer has
    /// not listed is rebuilt from its id.
    public func takeOpenRequest(from notifier: ReplyNotifier) -> (peerID: String, chat: ChatSummary)? {
        guard loaded, let open = notifier.pendingOpen, let feed = feeds[open.peerID] else { return nil }
        notifier.pendingOpen = nil
        let kind = String(open.chatID.prefix { $0 != ":" })
        let chat = feed.chats.first { $0.id == open.chatID } ?? ChatSummary(
            id: open.chatID, peer: feed.peer, title: open.title, harness: Harness(kind: kind),
            lastActivity: .now, busy: false, account: nil)
        return (open.peerID, chat)
    }

    /// A computer is paired and no pairing is under way, so first-run setup is done.
    public var isSetUp: Bool { !peers.isEmpty && pairing == .idle }

    /// First-run setup shows once the list is read, until the owner finishes it, while no computer is
    /// paired or a pairing is under way.
    public func needsSetup(finished: Bool) -> Bool {
        loaded && !finished && (peers.isEmpty || pairing != .idle)
    }
}

extension ComputerFeed {
    /// Applies each computer's path changes until cancelled. `reached` runs each time a path comes up.
    public static func follow(
        _ watched: [(feed: ComputerFeed, paths: AsyncStream<ComputerPath>)],
        reached: @escaping @MainActor () async -> Void
    ) async {
        var tasks: [Task<Void, Never>] = []
        for (feed, stream) in watched {
            tasks.append(Task { @MainActor in
                var connected = false
                for await path in stream {
                    feed.apply(path)
                    let now = path == .nearby || path == .direct || path == .relayed || path == .online
                    if now && !connected { Task { await reached() } }
                    connected = now
                }
            })
        }
        await finishTogether(tasks)
    }
}

/// Waits for every task; cancelling the caller cancels them all.
func finishTogether(_ tasks: [Task<Void, Never>]) async {
    await withTaskCancellationHandler {
        for task in tasks { await task.value }
    } onCancel: {
        for task in tasks { task.cancel() }
    }
}
