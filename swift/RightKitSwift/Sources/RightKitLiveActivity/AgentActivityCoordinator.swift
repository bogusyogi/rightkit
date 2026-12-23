// One Live Activity per working agent: which to start, update, alert and end as an event adapter
// publishes. The host owns the attributes type, the wording and the answer intent.
#if canImport(ActivityKit) && os(iOS)
@preconcurrency import ActivityKit
import Combine
import Foundation

public enum AgentActivityUpdateKind: String, Equatable, Sendable {
    case needsYou
    case working
    case toReview
}

public struct AgentActivityBot: Equatable, Sendable {
    public let id: String
    public let threadId: String
    public let name: String
    public let color: String
    public let face: String

    public init(
        id: String,
        threadId: String,
        name: String,
        color: String,
        face: String = "idle"
    ) {
        self.id = id
        self.threadId = threadId
        self.name = name
        self.color = color
        self.face = face
    }
}

public struct AgentActivityCard: Equatable, Sendable {
    public let isPending: Bool
    public let requestId: String?
    public let options: [String]
    public let isPermission: Bool
    public let title: String

    public init(
        isPending: Bool = false,
        requestId: String? = nil,
        options: [String] = [],
        isPermission: Bool = false,
        title: String = ""
    ) {
        self.isPending = isPending
        self.requestId = requestId
        self.options = options
        self.isPermission = isPermission
        self.title = title
    }
}

public struct AgentActivityUpdate: Equatable, Sendable {
    public let bot: AgentActivityBot
    public let kind: AgentActivityUpdateKind
    public let line: String
    public let card: AgentActivityCard?

    public init(
        bot: AgentActivityBot,
        kind: AgentActivityUpdateKind,
        line: String,
        card: AgentActivityCard? = nil
    ) {
        self.bot = bot
        self.kind = kind
        self.line = line
        self.card = card
    }

    public var displayLine: String { line.isEmpty ? (card?.title ?? "") : line }
    public var pendingRequestId: String? { card?.isPending == true ? card?.requestId : nil }
    public var pendingOptions: [String] { card?.isPending == true ? (card?.options ?? []) : [] }
    public var isPermission: Bool { card?.isPermission ?? false }
}

public struct AgentActivityState: Equatable, Sendable {
    public let updates: [AgentActivityUpdate]

    public init(updates: [AgentActivityUpdate] = []) {
        self.updates = updates
    }
}

@MainActor
public protocol AgentActivityEventAdapter: AnyObject {
    var liveActivityState: AnyPublisher<AgentActivityState, Never> { get }

    func answer(
        threadId: String,
        requestId: String,
        choice: String,
        isPermission: Bool
    ) async
}

/// The activities of one attributes type, shared by every coordinator so that one coordinator never
/// ends another's. The host keeps one for the life of the process.
@MainActor
public final class AgentActivityHub<Attributes: ActivityAttributes & Sendable>
where Attributes.ContentState: Sendable {
    let host = KeyedLiveActivityHost<String, Attributes>()
    var wantedByOwner: [ObjectIdentifier: Set<String>] = [:]
    var orphansReconciled = false
    let key: @Sendable (Attributes) -> String

    public init(key: @escaping @Sendable (Attributes) -> String) {
        self.key = key
    }

    var liveIds: Set<String> {
        wantedByOwner.values.reduce(into: Set<String>()) { $0.formUnion($1) }
    }
}

@MainActor
public final class AgentActivityCoordinator<Attributes: ActivityAttributes & Sendable>
where Attributes.ContentState: Sendable {
    public typealias AnswerHandler = @Sendable (
        _ threadId: String, _ requestId: String, _ choice: String, _ isPermission: Bool
    ) async -> Void

    private let hub: AgentActivityHub<Attributes>
    private let attributes: (AgentActivityBot) -> Attributes
    private let content: (AgentActivityUpdate, _ since: Date) -> Attributes.ContentState
    private let requestId: (Attributes.ContentState) -> String?
    private let alert: (Attributes.ContentState) -> AlertConfiguration
    private let installAnswerHandler: (@escaping AnswerHandler) -> Void
    private var cancellable: AnyCancellable?
    private var lastSent: [String: Attributes.ContentState] = [:]
    private var since: [String: (kind: AgentActivityUpdateKind, at: Date)] = [:]

    public init(
        hub: AgentActivityHub<Attributes>,
        attributes: @escaping (AgentActivityBot) -> Attributes,
        content: @escaping (AgentActivityUpdate, _ since: Date) -> Attributes.ContentState,
        requestId: @escaping (Attributes.ContentState) -> String?,
        alert: @escaping (Attributes.ContentState) -> AlertConfiguration,
        installAnswerHandler: @escaping (@escaping AnswerHandler) -> Void
    ) {
        self.hub = hub
        self.attributes = attributes
        self.content = content
        self.requestId = requestId
        self.alert = alert
        self.installAnswerHandler = installAnswerHandler
    }

    deinit {
        let owner = ObjectIdentifier(self)
        let hub = hub
        Task { @MainActor in
            hub.wantedByOwner[owner] = nil
            await hub.host.endAll(except: hub.liveIds, policy: .immediate)
        }
    }

    public func attach(to adapter: any AgentActivityEventAdapter) {
        installAnswerHandler { @MainActor [weak adapter] threadId, requestId, choice, isPermission in
            await adapter?.answer(
                threadId: threadId,
                requestId: requestId,
                choice: choice,
                isPermission: isPermission
            )
        }
        cancellable = adapter.liveActivityState
            .debounce(for: .milliseconds(400), scheduler: DispatchQueue.main)
            .sink { [weak self] state in
                Task { @MainActor [weak self] in
                    await self?.sync(state)
                }
            }
    }

    private func contentState(for update: AgentActivityUpdate) -> Attributes.ContentState {
        let id = update.bot.id
        if since[id]?.kind != update.kind { since[id] = (update.kind, Date()) }
        return content(update, since[id]?.at ?? Date())
    }

    private func deliver(_ update: AgentActivityUpdate, content state: Attributes.ContentState) async -> Bool {
        let bot = update.bot
        let needsYouAlert = update.kind == .needsYou ? alert(state) : nil
        let activityContent = ActivityContent(state: state, staleDate: nil)
        if hub.host.activity(for: bot.id) != nil {
            let newAsk = update.kind == .needsYou && lastSent[bot.id].flatMap(requestId) != requestId(state)
            await hub.host.update(key: bot.id, content: activityContent, alert: newAsk ? needsYouAlert : nil)
            return true
        }
        do {
            let botId = bot.id
            let key = hub.key
            let outcome = try await hub.host.start(
                key: bot.id,
                attributes: attributes(bot),
                content: activityContent,
                isMatchingOrphan: { key($0.attributes) == botId }
            )
            if outcome == .adopted || needsYouAlert != nil {
                await hub.host.update(key: bot.id, content: activityContent, alert: needsYouAlert)
            }
            return true
        } catch {
            return false
        }
    }

    private func sync(_ state: AgentActivityState) async {
        let wanted = state.updates.filter { $0.kind != .toReview }
        let ids = Set(wanted.map(\.bot.id))
        let owner = ObjectIdentifier(self)
        hub.wantedByOwner[owner] = ids
        since = since.filter { ids.contains($0.key) }
        lastSent = lastSent.filter { ids.contains($0.key) }
        for update in wanted {
            let bot = update.bot
            let content = contentState(for: update)
            if lastSent[bot.id] == content { continue }
            guard await deliver(update, content: content) else { continue }
            lastSent[bot.id] = content
        }
        await hub.host.endAll(except: hub.liveIds, policy: .immediate)
        if !hub.orphansReconciled {
            hub.orphansReconciled = true
            let hub = hub
            await hub.host.endForeignOrphans(isClaimed: { hub.liveIds.contains(hub.key($0.attributes)) })
        }
    }
}
#endif
