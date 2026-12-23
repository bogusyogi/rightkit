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
                if !locked() { await refreshReceived(client: client) }
            }
            try? await Task.sleep(for: .seconds(4))
        }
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
}
