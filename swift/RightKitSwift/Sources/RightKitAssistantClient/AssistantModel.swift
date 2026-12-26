import Foundation
import Observation
import RightKitMeshClient

/// The words the assistant model returns. The host owns every one of them.
public struct AssistantWording: Sendable {
    public var noAskHost = ""
    public var noActHost = ""
    public var noInboxHost = ""
    public var noRequestHost = ""
    public var noScheduleHost = ""
    public var noRuleHost = ""
    public var notEnrolled = ""
    public var relayExpired = ""
    public var targetLost = ""
    public var sendHeldReason = ""
    public var heldApproved = ""
    public var heldDeclined = ""
    public var scheduleConfirmed = ""
    public var ruleApproved = ""
    public var emptyAnswer: @Sendable (_ computer: String) -> String = { _ in "" }
    public var askTimeout: @Sendable (_ computer: String) -> String = { _ in "" }
    public var cancelled: @Sendable (_ computer: String) -> String = { _ in "" }
    public var uncertain: @Sendable (_ computer: String) -> String = { _ in "" }
    public var couldNotAnswer: @Sendable (_ computer: String, _ words: String?) -> String = { _, _ in "" }
    /// The words for a computer's refusal, or nil to keep what the computer said.
    public var refusal: @Sendable (_ refusal: AssistantRefusal, _ computer: String) -> String? = { _, _ in nil }
    public var itemChanged: @Sendable (_ computer: String) -> String = { _ in "" }
    public var requestChanged: @Sendable (_ computer: String) -> String = { _ in "" }
    public var scheduleChanged: @Sendable (_ computer: String) -> String = { _ in "" }
    public var ruleRevised: @Sendable (_ computer: String) -> String = { _ in "" }
    public var otherComputer: @Sendable (_ computer: String) -> String = { _ in "" }
    public var otherRequest: @Sendable (_ computer: String) -> String = { _ in "" }
    public var inboxActReason: @Sendable (_ label: String) -> String = { _ in "" }
    public var scheduleReason: @Sendable (_ label: String) -> String = { _ in "" }
    public var ruleReason: @Sendable (_ id: String, _ revision: Int) -> String = { _, _ in "" }
    public var actReason: @Sendable (_ place: String, _ request: String) -> String = { _, _ in "" }
    public var profileSaved: @Sendable (_ outcome: ProfileAnswerOutcome, _ area: String, _ value: String) -> String = {
        _, _, _ in ""
    }

    public init() {}
}

/// The host's names and keys for the assistant model.
public struct AssistantConfiguration: Sendable {
    public let domains: OwnerSigningDomains
    public let wording: AssistantWording
    /// Leads the id of each question this phone sends.
    public let clientIDPrefix: String
    /// The defaults key of the computer that last ran a request.
    public let lastRunnerKey: String
    /// The defaults key of the profile questions put off for a week.
    public let profileSkipKey: String
    public let computerName: @Sendable (Peer) -> String

    public init(
        domains: OwnerSigningDomains, wording: AssistantWording, clientIDPrefix: String, lastRunnerKey: String,
        profileSkipKey: String, computerName: @escaping @Sendable (Peer) -> String
    ) {
        self.domains = domains
        self.wording = wording
        self.clientIDPrefix = clientIDPrefix
        self.lastRunnerKey = lastRunnerKey
        self.profileSkipKey = profileSkipKey
        self.computerName = computerName
    }
}

/// A failure of the approval key with the signer's words. Not a `ChatError`: the computer was never asked.
private struct KeyFailure: LocalizedError {
    let errorDescription: String?
}

/// The phone's assistant: which computer answers, its questions, actions, Inbox, approvals and profile questions.
@MainActor @Observable
public final class AssistantModel {
    private let client: any AssistantMeshClient
    private let signer: any ApprovalSigning
    private let configuration: AssistantConfiguration
    private let peers: @MainActor () -> [Peer]
    private let orderedPeers: @MainActor () -> [Peer]

    private var wording: AssistantWording { configuration.wording }
    private var domains: OwnerSigningDomains { configuration.domains }
    private func name(_ peer: Peer) -> String { configuration.computerName(peer) }

    public private(set) var host: Peer?
    public private(set) var abilities = AssistantAbilities()
    public private(set) var items: [AgentInboxItem] = []
    public private(set) var inboxLoaded = false
    public private(set) var inboxFailure: String?
    public var focusedItemID: String?
    public var showInbox = false
    public var showApprovals = false
    public var showThread = false
    public private(set) var threadLines: [AssistantThreadLine]?
    public private(set) var threadFailure: String?

    private var hostCheckedAt: Date?
    private var refreshing = false

    public init(
        client: any AssistantMeshClient, signer: any ApprovalSigning, configuration: AssistantConfiguration,
        peers: @escaping @MainActor () -> [Peer], orderedPeers: @escaping @MainActor () -> [Peer]
    ) {
        self.client = client
        self.signer = signer
        self.configuration = configuration
        self.peers = peers
        self.orderedPeers = orderedPeers
    }

    public func peer(deviceID: String?) -> Peer? {
        guard let deviceID else { return nil }
        return peers().first { $0.id == deviceID }
    }

    public var openItems: [AgentInboxItem] { items.filter { $0.state == "open" } }

    public var canAsk: Bool { host != nil && abilities.ask }
    public var canAct: Bool { host != nil && abilities.act }
    public var hasInbox: Bool { host != nil && abilities.inbox }
    public var hasThread: Bool { host != nil && abilities.thread }

    public func refreshThread() async {
        guard let peer = host, abilities.thread else { return }
        do {
            threadLines = try await client.threadTail(peer: peer, shown: 80)
            threadFailure = nil
        } catch let error as ChatError {
            threadFailure = friendly(error, host: peer).message
        } catch is CancellationError {
        } catch {
            threadFailure = error.localizedDescription
        }
    }

    public func noteRunner(_ peer: Peer) {
        UserDefaults.standard.set(peer.id, forKey: configuration.lastRunnerKey)
    }

    @discardableResult
    public func resolveHost(force: Bool = false) async -> Peer? {
        if !force, let hostCheckedAt, Date.now.timeIntervalSince(hostCheckedAt) < (host == nil ? 60 : 300) {
            return host
        }
        hostCheckedAt = .now
        let all = orderedPeers()
        let last = UserDefaults.standard.string(forKey: configuration.lastRunnerKey)
        let rest = all.filter { $0.platform != .server }
        let ordered = all.filter { $0.platform == .server } + rest.filter { $0.id == last } + rest.filter { $0.id != last }
        let client = self.client
        let answers = await withTaskGroup(of: (Int, AssistantAbilities?).self) { (group) -> [Int: AssistantAbilities] in
            for (index, peer) in ordered.enumerated() {
                group.addTask {
                    let found = try? await client.assistantAbilities(peer: peer)
                    return (index, found)
                }
            }
            var found: [Int: AssistantAbilities] = [:]
            for await (index, offered) in group {
                if let offered { found[index] = offered }
            }
            return found
        }
        if answers.isEmpty && host != nil { return host }
        for index in answers.keys.sorted() {
            guard let found = answers[index], found.ask || found.inbox || found.approvals || found.act || found.profile else { continue }
            host = ordered[index]
            abilities = found
            return host
        }
        host = nil
        abilities = AssistantAbilities()
        items = []
        return nil
    }

    public func prepareAsk() async throws -> PreparedAsk {
        guard let peer = await resolveHost(), abilities.ask else {
            throw ChatError(code: "no_host", message: wording.noAskHost, retryable: false)
        }
        return PreparedAsk(
            peer: peer,
            clientID: configuration.clientIDPrefix + UUID().uuidString.replacingOccurrences(of: "-", with: ""))
    }

    public func startAsk(_ prepared: PreparedAsk, question: String) async throws -> String {
        do {
            return try await client.askStart(peer: prepared.peer, question: question, clientID: prepared.clientID)
        } catch let error as ChatError {
            throw friendly(error, host: prepared.peer)
        }
    }

    public func cancelAsk(task: String?, prepared: PreparedAsk) async {
        if let task {
            try? await client.askCancel(peer: prepared.peer, taskID: task)
        } else {
            try? await client.askCancel(peer: prepared.peer, clientID: prepared.clientID)
        }
    }

    public func answer(task: String, peer: Peer, acting: Bool = false, onStatus: ((String) -> Void)? = nil) async throws -> String {
        let client = self.client
        let deadline = Date.now.addingTimeInterval(acting ? 900 : 360)
        var misses = 0
        while true {
            try Task.checkCancellation()
            do {
                let result = acting
                    ? try await client.actResult(peer: peer, taskID: task)
                    : try await client.askResult(peer: peer, taskID: task)
                misses = 0
                onStatus?(result.status)
                if result.status == "succeeded" {
                    let text = (result.text ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
                    guard !text.isEmpty else {
                        throw ChatError(code: "empty_answer", message: wording.emptyAnswer(name(peer)), retryable: false)
                    }
                    return text
                }
                if result.finished || ["failed", "cancelled", "uncertain"].contains(result.status) {
                    throw ChatError(code: "ask_failed", message: failure(result, host: peer), retryable: false)
                }
            } catch is CancellationError {
                throw CancellationError()
            } catch let error as ChatError where !error.retryable {
                throw friendly(error, host: peer)
            } catch {
                misses += 1
                if misses >= 5 { throw error }
            }
            guard Date.now < deadline else {
                throw ChatError(code: "ask_timeout", message: wording.askTimeout(name(peer)), retryable: true)
            }
            try await Task.sleep(for: .seconds(2))
        }
    }

    private func failure(_ result: AskResult, host: Peer) -> String {
        switch result.errorCode {
        case "relay_expired":
            return wording.relayExpired
        case "target_lost":
            return wording.targetLost
        default: break
        }
        switch result.status {
        case "cancelled": return wording.cancelled(name(host))
        case "uncertain": return wording.uncertain(name(host))
        default:
            if let words = result.error?.trimmingCharacters(in: .whitespacesAndNewlines), !words.isEmpty {
                return wording.couldNotAnswer(name(host), words)
            }
            return wording.couldNotAnswer(name(host), nil)
        }
    }

    private func friendly(_ error: ChatError, host: Peer) -> ChatError {
        guard let refusal = AssistantRefusal(code: error.code), let message = wording.refusal(refusal, name(host))
        else { return error }
        return ChatError(code: error.code, message: message, retryable: error.retryable)
    }

    public enum ActResult: Equatable, Sendable {
        case started
        case failed(String)
    }

    public func act(_ item: AgentInboxItem, action: AgentInboxItem.Action) async -> ActResult {
        guard let peer = host else { return .failed(wording.noInboxHost) }
        guard signer.isEnrolled else {
            return .failed(wording.notEnrolled)
        }
        let client = self.client
        do {
            let challenge = try await client.inboxActChallenge(peer: peer, item: item, action: action)
            let retry = challenge.retry
            guard challenge.digest == domains.inboxActDigest(item: item, action: action, retry: retry) else {
                await refreshInbox()
                return .failed(wording.itemChanged(name(peer)))
            }
            let message = domains.inboxActMessage(
                computer: challenge.computerDevice, phone: challenge.phoneDevice, requestID: challenge.requestID,
                digest: challenge.digest, nonce: challenge.nonce, expiresMs: challenge.expiresMs)
            let der = try await signer.sign(message, reason: wording.inboxActReason(action.label))
            let publicKey = try signer.publicKeyData()
            let signature = AdminSignature(
                sig: der.map { String(format: "%02x", $0) }.joined(), nonce: challenge.nonce,
                keyID: signer.keyID(of: publicKey))
            _ = try await client.inboxAct(peer: peer, item: item, action: action, retry: retry, signature: signature)
            await refreshInbox()
            return .started
        } catch let error as ChatError {
            return .failed(friendly(error, host: peer).message)
        } catch {
            return .failed(signer.words(for: error))
        }
    }

    public private(set) var held: [HeldApproval] = []
    public private(set) var schedules: [PhoneSchedule] = []
    public private(set) var rules: [PhoneRule] = []

    public var waitingCount: Int { held.count + schedules.count + rules.count }

    public func refreshApprovals() async {
        guard let peer = host, abilities.approvals else {
            held = []
            schedules = []
            rules = []
            return
        }
        let client = self.client
        do { held = try await client.heldList(peer: peer) } catch is ChatError { held = [] } catch {}
        do { schedules = try await client.schedulesPending(peer: peer) } catch is ChatError { schedules = [] } catch {}
        do { rules = try await client.rulesPending(peer: peer) } catch is ChatError { rules = [] } catch {}
    }

    public enum OwnerResult: Equatable, Sendable {
        case done(String)
        case failed(String)
    }

    private func ownerSignature(tag: String, challenge: OwnerChallenge, reason: String) async throws -> AdminSignature {
        let message = OwnerSigningDomains.ownerMessage(tag: tag, challenge: challenge)
        let der = try await signer.sign(message, reason: reason)
        let publicKey = try signer.publicKeyData()
        return AdminSignature(
            sig: der.map { String(format: "%02x", $0) }.joined(), nonce: challenge.nonce,
            keyID: signer.keyID(of: publicKey))
    }

    private func ownerFailure(_ error: Error, peer: Peer) -> OwnerResult {
        if let error = error as? ChatError { return .failed(friendly(error, host: peer).message) }
        return .failed(signer.words(for: error))
    }

    public func approveHeld(_ item: HeldApproval) async -> OwnerResult {
        guard let peer = host else { return .failed(wording.noRequestHost) }
        guard signer.isEnrolled else { return .failed(wording.notEnrolled) }
        let client = self.client
        do {
            let challenge = try await client.heldChallenge(peer: peer, id: item.id)
            guard challenge.digest == domains.heldDigest(item) else {
                await refreshApprovals()
                return .failed(wording.requestChanged(name(peer)))
            }
            let signature = try await ownerSignature(tag: domains.heldTag, challenge: challenge, reason: wording.sendHeldReason)
            try await client.heldApprove(peer: peer, id: item.id, signature: signature)
            await refreshApprovals()
            return .done(wording.heldApproved)
        } catch {
            return ownerFailure(error, peer: peer)
        }
    }

    public func denyHeld(_ item: HeldApproval) async -> OwnerResult {
        guard let peer = host else { return .failed(wording.noRequestHost) }
        do {
            try await client.heldDeny(peer: peer, id: item.id)
            await refreshApprovals()
            return .done(wording.heldDeclined)
        } catch {
            return ownerFailure(error, peer: peer)
        }
    }

    public func confirmSchedule(_ schedule: PhoneSchedule) async -> OwnerResult {
        guard let peer = host else { return .failed(wording.noScheduleHost) }
        guard signer.isEnrolled else { return .failed(wording.notEnrolled) }
        let client = self.client
        do {
            let challenge = try await client.scheduleChallenge(peer: peer, id: schedule.id)
            guard challenge.digest == domains.scheduleDigest(schedule) else {
                await refreshApprovals()
                return .failed(wording.scheduleChanged(name(peer)))
            }
            let signature = try await ownerSignature(
                tag: domains.scheduleTag, challenge: challenge, reason: wording.scheduleReason(schedule.label))
            try await client.scheduleConfirm(peer: peer, id: schedule.id, signature: signature)
            await refreshApprovals()
            return .done(wording.scheduleConfirmed)
        } catch {
            return ownerFailure(error, peer: peer)
        }
    }

    public func approveRule(_ rule: PhoneRule) async -> OwnerResult {
        guard let peer = host else { return .failed(wording.noRuleHost) }
        guard signer.isEnrolled else { return .failed(wording.notEnrolled) }
        let client = self.client
        do {
            let challenge = try await client.ruleChallenge(peer: peer, id: rule.id)
            guard challenge.digest == domains.ruleDigest(rule) else {
                await refreshApprovals()
                return .failed(wording.ruleRevised(name(peer)))
            }
            let signature = try await ownerSignature(
                tag: domains.ruleTag, challenge: challenge, reason: wording.ruleReason(rule.id, rule.revision))
            try await client.ruleApprove(peer: peer, rule: rule, signature: signature)
            await refreshApprovals()
            return .done(wording.ruleApproved)
        } catch {
            return ownerFailure(error, peer: peer)
        }
    }

    public func startAct(_ request: String, clientID: String, target: ActTarget? = nil) async throws -> (task: String, peer: Peer) {
        guard let peer = await resolveHost(), abilities.act else {
            throw ChatError(code: "no_host", message: wording.noActHost, retryable: false)
        }
        guard signer.isEnrolled else {
            throw ChatError(code: "key_not_enrolled", message: wording.notEnrolled, retryable: false)
        }
        let client = self.client
        let text = request.trimmingCharacters(in: .whitespacesAndNewlines)
        do {
            let challenge = try await client.actChallenge(peer: peer, request: text, clientID: clientID, device: target?.deviceID)
            let digest: String
            let tag: String
            if let target {
                digest = domains.relayDigest(target: target.deviceID, clientID: clientID, request: text)
                tag = domains.relayTag
                guard challenge.tag == tag, challenge.device == target.deviceID else {
                    throw ChatError(code: "digest_mismatch", message: wording.otherComputer(name(peer)), retryable: false)
                }
            } else {
                digest = domains.actDigest(clientID: clientID, request: text)
                tag = domains.actTag
            }
            guard challenge.digest == digest else {
                throw ChatError(code: "digest_mismatch", message: wording.otherRequest(name(peer)), retryable: false)
            }
            let place = target?.name ?? name(peer)
            let signature = try await ownerSignature(
                tag: tag, challenge: challenge, reason: wording.actReason(place, String(text.prefix(80))))
            let task = try await client.actStart(
                peer: peer, request: text, clientID: clientID, device: target?.deviceID,
                expiresMs: challenge.expiresMs, signature: signature)
            return (task, peer)
        } catch let error as ChatError {
            throw friendly(error, host: peer)
        } catch {
            guard let words = signer.failureMessage(for: error) else { throw error }
            throw KeyFailure(errorDescription: words)
        }
    }

    public private(set) var actTargets: [ActTarget] = []
    public var selectedTargetID: String?

    public var selectedTarget: ActTarget? { actTargets.first { $0.deviceID == selectedTargetID } }

    public func refreshTargets() async {
        guard let peer = host, abilities.act else {
            actTargets = []
            selectedTargetID = nil
            return
        }
        do { actTargets = try await client.actTargets(peer: peer) } catch is ChatError { actTargets = [] } catch {}
        if selectedTarget == nil { selectedTargetID = nil }
    }

    public func cancelAct(task: String, peer: Peer) async {
        try? await client.actCancel(peer: peer, taskID: task)
    }

    public private(set) var profileQuestion: ProfileThreadQuestion?
    public private(set) var profileSaved: String?
    public private(set) var profileFailure: String?
    public private(set) var profileSaving = false

    private var profileNotNow: Set<String> = []

    private func skipped() -> [String: Double] {
        UserDefaults.standard.dictionary(forKey: configuration.profileSkipKey) as? [String: Double] ?? [:]
    }

    public func refreshProfile() async {
        guard let peer = host, abilities.profile else {
            profileQuestion = nil
            return
        }
        guard profileQuestion == nil, !profileSaving else { return }
        do {
            let due = try await client.profileQuestions(peer: peer, limit: 5)
            let until = skipped()
            let now = Date.now.timeIntervalSince1970
            let next = due.first { question in
                !profileNotNow.contains(question.id) && (until[question.id] ?? 0) <= now
            }
            profileQuestion = next
            profileFailure = nil
        } catch is ChatError {
            profileQuestion = nil
        } catch {}
    }

    public func canAnswerProfile(_ text: String) -> Bool {
        ProfileAnswerRules.canAnswer(text, saving: profileSaving)
    }

    public func answerProfile(_ question: ProfileThreadQuestion, text: String) async {
        let typed = ProfileAnswerRules.typed(text)
        guard let peer = host, canAnswerProfile(text) else { return }
        profileSaving = true
        profileFailure = nil
        profileSaved = nil
        defer { profileSaving = false }
        do {
            let outcome = try await client.profileAnswer(
                peer: peer, area: question.area, key: question.key, value: String(typed.prefix(1000)))
            profileSaved = wording.profileSaved(
                ProfileAnswerOutcome(word: outcome), question.area, ProfileAnswerRules.shown(typed))
            profileQuestion = nil
            await refreshProfile()
        } catch let error as ChatError {
            profileFailure = friendly(error, host: peer).message
        } catch {
            profileFailure = error.localizedDescription
        }
    }

    public func putOffProfile(_ question: ProfileThreadQuestion, forAWeek: Bool) async {
        if forAWeek {
            var until = skipped()
            until[question.id] = Date.now.addingTimeInterval(7 * 86_400).timeIntervalSince1970
            UserDefaults.standard.set(until, forKey: configuration.profileSkipKey)
        } else {
            profileNotNow.insert(question.id)
        }
        profileQuestion = nil
        profileSaved = nil
        await refreshProfile()
    }

    public func refreshInbox(force: Bool = false) async {
        guard !refreshing else { return }
        refreshing = true
        defer { refreshing = false }
        guard let peer = await resolveHost(force: force), abilities.inbox else {
            items = []
            inboxFailure = nil
            inboxLoaded = true
            return
        }
        let client = self.client
        do {
            var list = try await client.inboxList(peer: peer, state: .active, limit: 50)
            if let focus = focusedItemID, !list.contains(where: { $0.id == focus }),
               let all = try? await client.inboxList(peer: peer, state: .all, limit: 200),
               let named = all.first(where: { $0.id == focus }) {
                list.insert(named, at: 0)
            }
            items = list
            inboxFailure = nil
        } catch let error as ChatError {
            items = []
            inboxFailure = friendly(error, host: peer).message
        } catch {
        }
        inboxLoaded = true
    }

    public func dismiss(_ item: AgentInboxItem) async -> String? {
        guard let peer = host else { return wording.noInboxHost }
        do {
            try await client.inboxDismiss(peer: peer, id: item.id)
            items.removeAll { $0.id == item.id }
            return nil
        } catch let error as ChatError {
            return friendly(error, host: peer).message
        } catch {
            return error.localizedDescription
        }
    }

    public func snooze(_ item: AgentInboxItem, forSeconds seconds: Int) async -> String? {
        guard let peer = host else { return wording.noInboxHost }
        do {
            try await client.inboxSnooze(peer: peer, id: item.id, forSeconds: seconds)
            await refreshInbox()
            return nil
        } catch let error as ChatError {
            return friendly(error, host: peer).message
        } catch {
            return error.localizedDescription
        }
    }
}
