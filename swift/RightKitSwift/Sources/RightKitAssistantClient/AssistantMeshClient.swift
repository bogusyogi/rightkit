import Foundation
import RightKitMeshClient
import RightKitNotifications

/// The assistant calls to a paired computer.
public protocol AssistantMeshClient: Sendable {
    func assistantAbilities(peer: Peer) async throws -> AssistantAbilities
    func threadTail(peer: Peer, shown: Int) async throws -> [AssistantThreadLine]
    func askStart(peer: Peer, question: String, clientID: String) async throws -> String
    func askResult(peer: Peer, taskID: String) async throws -> AskResult
    func askCancel(peer: Peer, clientID: String) async throws
    func askCancel(peer: Peer, taskID: String) async throws
    func inboxList(peer: Peer, state: AgentInboxState, limit: Int) async throws -> [AgentInboxItem]
    func inboxDismiss(peer: Peer, id: String) async throws
    func inboxSnooze(peer: Peer, id: String, forSeconds: Int) async throws
    func inboxActChallenge(peer: Peer, item: AgentInboxItem, action: AgentInboxItem.Action) async throws -> InboxActChallenge
    func inboxAct(peer: Peer, item: AgentInboxItem, action: AgentInboxItem.Action, retry: Int,
                  signature: AdminSignature) async throws -> String
    func pushRegister(peer: Peer, token: String, environment: String, bundleID: String) async throws
    func profileQuestions(peer: Peer, limit: Int) async throws -> [ProfileThreadQuestion]
    func profileAnswer(peer: Peer, area: String, key: String, value: String) async throws -> String
    func heldList(peer: Peer) async throws -> [HeldApproval]
    func heldChallenge(peer: Peer, id: String) async throws -> OwnerChallenge
    func heldApprove(peer: Peer, id: String, signature: AdminSignature) async throws
    func heldDeny(peer: Peer, id: String) async throws
    func schedulesPending(peer: Peer) async throws -> [PhoneSchedule]
    func scheduleChallenge(peer: Peer, id: String) async throws -> OwnerChallenge
    func scheduleConfirm(peer: Peer, id: String, signature: AdminSignature) async throws
    func rulesPending(peer: Peer) async throws -> [PhoneRule]
    func ruleChallenge(peer: Peer, id: String) async throws -> OwnerChallenge
    func ruleApprove(peer: Peer, rule: PhoneRule, signature: AdminSignature) async throws
    func actTargets(peer: Peer) async throws -> [ActTarget]
    func actChallenge(peer: Peer, request: String, clientID: String, device: String?) async throws -> OwnerChallenge
    func actStart(peer: Peer, request: String, clientID: String, device: String?, expiresMs: UInt64,
                  signature: AdminSignature) async throws -> String
    func actResult(peer: Peer, taskID: String) async throws -> AskResult
    func actCancel(peer: Peer, taskID: String) async throws
}

/// A question about to be sent: the computer that takes it and the id that makes a resend the same question.
public struct PreparedAsk: Sendable, Equatable {
    public let peer: Peer
    public let clientID: String

    public init(peer: Peer, clientID: String) {
        self.peer = peer
        self.clientID = clientID
    }
}

extension MeshChatClient: AssistantMeshClient {}

/// Every call an app makes to a paired computer.
public protocol PairedComputerClient:
    ComputerClient, AssistantMeshClient, SendClient, SpotClient, ChatThreadClient, ApprovalMeshClient {
    func chats(peer: Peer) async throws -> [ChatSummary]
}

extension MeshChatClient: PairedComputerClient {}

extension PushRegistrar {
    /// Changes when the token or the computers do.
    public func handOffKey(for peers: [Peer]) -> String {
        (token ?? "") + "|" + peers.map(\.id).joined(separator: ",")
    }

    /// Gives the token to each computer that sends pushes and does not hold it yet.
    public func handOff(peers: [Peer], client: any AssistantMeshClient, bundleID: String) async {
        await handOff(
            peers, id: \.id,
            acceptsPush: { (try? await client.assistantAbilities(peer: $0))?.push == true },
            register: {
                try await client.pushRegister(
                    peer: $0, token: $1, environment: Self.environment, bundleID: bundleID)
            })
    }
}

extension MeshChatClient {
    public func assistantAbilities(peer: Peer) async throws -> AssistantAbilities {
        let hello: AssistantHello = try await call(peer, "phone.hello", params: [:], timeout: 15)
        return AssistantAbilities(advertisedMethods: hello.methods)
    }
    public func threadTail(peer: Peer, shown: Int) async throws -> [AssistantThreadLine] {
        let first: AssistantThreadAnswer = try await call(
            peer, "thread.read", params: ["after": 0, "limit": shown], timeout: 30)
        guard first.lastOrder > shown else { return first.messages }
        let tail: AssistantThreadAnswer = try await call(
            peer, "thread.read", params: ["after": first.lastOrder - shown, "limit": shown], timeout: 30)
        return tail.messages
    }
    public func profileQuestions(peer: Peer, limit: Int) async throws -> [ProfileThreadQuestion] {
        let asked: AssistantProfileQuestions = try await call(
            peer, "profile.questions", params: ["limit": min(max(limit, 1), 10)], timeout: 30)
        return asked.threadQuestions
    }

    public func profileAnswer(peer: Peer, area: String, key: String, value: String) async throws -> String {
        let saved: AssistantProfileSaved = try await call(
            peer, "profile.answer", params: ["area": area, "key": key, "value": value], timeout: 30)
        return saved.outcome ?? "created"
    }

    public func askStart(peer: Peer, question: String, clientID: String) async throws -> String {
        let params: [String: Any] = ["question": question, "clientMsgId": clientID]
        var attempt = 0
        while true {
            do {
                let started: AssistantAskStarted = try await call(peer, "ask.start", params: params, timeout: 30)
                return started.taskId
            } catch let error as ChatError where error.retryable && attempt < 2 {
                attempt += 1
                try await Task.sleep(for: .seconds(2))
            }
        }
    }

    public func askResult(peer: Peer, taskID: String) async throws -> AskResult {
        let answer: AssistantAskAnswer = try await call(peer, "ask.result", params: ["taskId": taskID], timeout: 30)
        return answer.result
    }

    public func askCancel(peer: Peer, clientID: String) async throws {
        let _: EmptyAck = try await call(peer, "ask.cancel", params: ["clientMsgId": clientID], timeout: 30)
    }

    public func askCancel(peer: Peer, taskID: String) async throws {
        let _: EmptyAck = try await call(peer, "ask.cancel", params: ["taskId": taskID], timeout: 30)
    }

    public func inboxList(peer: Peer, state: AgentInboxState, limit: Int) async throws -> [AgentInboxItem] {
        let list: AssistantInboxList = try await call(
            peer, "inbox.list", params: ["state": state.rawValue, "limit": min(max(limit, 1), 200)], timeout: 30)
        return list.agentItems
    }

    public func inboxDismiss(peer: Peer, id: String) async throws {
        let _: EmptyAck = try await call(peer, "inbox.dismiss", params: ["id": id], timeout: 30)
    }

    public func inboxSnooze(peer: Peer, id: String, forSeconds: Int) async throws {
        let _: EmptyAck = try await call(peer, "inbox.snooze", params: ["id": id, "forSeconds": forSeconds], timeout: 30)
    }

    public func pushRegister(peer: Peer, token: String, environment: String, bundleID: String) async throws {
        let params: [String: Any] = ["token": token, "environment": environment, "bundleId": bundleID]
        let _: EmptyAck = try await call(peer, "push.register", params: params, timeout: 30)
    }
}

private struct EmptyAck: Decodable {}
