import Foundation
import Observation

/// The calls on the part of a computer handed to the phone.
public protocol SpotClient: Sendable {
    func spotFrame(peer: Peer, id: String) async throws -> Data
    func spotInput(peer: Peer, id: String, events: [SpotEvent]) async throws
    func spotEnd(peer: Peer, id: String, done: Bool) async throws
}

extension MeshChatClient: SpotClient {}

/// The sentences a takeover shows. The host supplies every one of them.
public struct SpotWording: Sendable {
    public let couldNotReach: @Sendable (_ computerName: String) -> String
    public let endNotReached: @Sendable (_ computerName: String) -> String

    public init(
        couldNotReach: @escaping @Sendable (_ computerName: String) -> String,
        endNotReached: @escaping @Sendable (_ computerName: String) -> String
    ) {
        self.couldNotReach = couldNotReach
        self.endNotReached = endNotReached
    }
}

/// One takeover: the pictures it polls and the input it sends, in order.
/// `Picture` is the host's decoded image type.
@MainActor @Observable
public final class SpotSession<Picture> {
    public private(set) var image: Picture?
    public private(set) var problem: String?
    /// What the owner is typing. The host clears it when the view goes away.
    public var text = ""

    private var chain: Task<Void, Never>?

    private let client: any SpotClient
    private let computer: Peer
    private let computerName: String
    private let id: String
    private let wording: SpotWording
    private let decode: (Data) -> Picture?

    public init(
        client: any SpotClient, computer: Peer, computerName: String, id: String, wording: SpotWording,
        decode: @escaping (Data) -> Picture?
    ) {
        self.client = client
        self.computer = computer
        self.computerName = computerName
        self.id = id
        self.wording = wording
        self.decode = decode
    }

    public func push(_ events: [SpotEvent]) {
        let before = chain
        let client = client, computer = computer, id = id
        chain = Task {
            await before?.value
            do {
                try await client.spotInput(peer: computer, id: id, events: events)
                problem = nil
            } catch let error as ChatError {
                problem = error.message
            } catch {
                problem = wording.couldNotReach(computerName)
            }
        }
    }

    /// Ends the takeover. True once the computer has taken it (or no longer has it), after `ended` has run.
    public func finish(done: Bool, ended: @MainActor () async -> Void) async -> Bool {
        text = ""
        await chain?.value
        do {
            try await client.spotEnd(peer: computer, id: id, done: done)
        } catch let error as ChatError where error.code == "no_takeover" {
        } catch let error as ChatError {
            problem = error.message
            return false
        } catch {
            problem = wording.endNotReached(computerName)
            return false
        }
        await ended()
        return true
    }

    /// Reads pictures until the task is cancelled. True when the takeover is over, after `ended` has run.
    public func poll(ended: @MainActor () async -> Void) async -> Bool {
        while !Task.isCancelled {
            do {
                let picture = try await client.spotFrame(peer: computer, id: id)
                if let decoded = decode(picture) { image = decoded }
            } catch let error as ChatError where error.code == "no_takeover" {
                await ended()
                return true
            } catch let error as ChatError {
                image = nil
                problem = error.message
            } catch {
                image = nil
                problem = wording.couldNotReach(computerName)
            }
            do { try await Task.sleep(for: .seconds(1.5)) } catch { return false }
        }
        return false
    }
}
