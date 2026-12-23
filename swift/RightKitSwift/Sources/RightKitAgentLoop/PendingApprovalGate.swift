import Foundation
import Observation

/// The device lock the app asks before a send is let through. The app's lock screen does the asking.
@MainActor
public protocol AgentApprovalLock: AnyObject {
    func approve(reason: String) async -> Bool
}

/// Holds each agent send until the owner approves or declines it. A caller that waits here is resumed
/// once; cancelling the waiting task declines it.
@MainActor @Observable
public final class PendingApprovalGate {
    public struct Action: Identifiable, Sendable, Equatable {
        public let id: String
        public let verb: String
        public let computerName: String
        public let destination: String
        public let payload: String
        public let asked: Date

        public init(id: String, verb: String, computerName: String, destination: String, payload: String, asked: Date) {
            self.id = id
            self.verb = verb
            self.computerName = computerName
            self.destination = destination
            self.payload = payload
            self.asked = asked
        }
    }

    public private(set) var pending: [Action] = []
    public private(set) var asking = false
    public private(set) var failure: String?
    private var waiters: [String: CheckedContinuation<Bool, Never>] = [:]
    private let lock: any AgentApprovalLock
    private let notApproved: String
    private let reasonFor: @Sendable (Action) -> String

    /// - Parameters:
    ///   - notApproved: the note shown when the lock refuses.
    ///   - reason: the line the lock shows for an action.
    public init(lock: any AgentApprovalLock, notApproved: String, reason: @escaping @Sendable (Action) -> String) {
        self.lock = lock
        self.notApproved = notApproved
        self.reasonFor = reason
    }

    public func request(_ action: Action) async -> Bool {
        await withTaskCancellationHandler {
            await withCheckedContinuation { (continuation: CheckedContinuation<Bool, Never>) in
                pending.append(action)
                waiters[action.id] = continuation
                if Task.isCancelled { resolve(action.id, approved: false) }
            }
        } onCancel: {
            Task { @MainActor in self.resolve(action.id, approved: false) }
        }
    }

    public func approve(_ id: String) async {
        guard !asking, let action = pending.first(where: { $0.id == id }) else { return }
        asking = true
        failure = nil
        let ok = await lock.approve(reason: reasonFor(action))
        asking = false
        if ok {
            resolve(id, approved: true)
        } else {
            failure = notApproved
        }
    }

    public func decline(_ id: String) { resolve(id, approved: false) }

    public func declineAll() {
        for action in pending { resolve(action.id, approved: false) }
    }

    private func resolve(_ id: String, approved: Bool) {
        pending.removeAll { $0.id == id }
        waiters.removeValue(forKey: id)?.resume(returning: approved)
    }
}
