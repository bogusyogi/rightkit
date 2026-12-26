#if !os(watchOS)
import Foundation
import Observation
import RightKitCloudSync

public enum CommandPaletteResultKind: Sendable {
    case insertPrompt(body: String)
    case action(id: String)
    case navigate(routeID: String)
}

public struct CommandPaletteResult: Identifiable, Sendable {
    public let id: String
    public let title: String
    public let subtitle: String?
    public let providerID: String
    public let kind: CommandPaletteResultKind

    public init(
        id: String,
        title: String,
        subtitle: String? = nil,
        providerID: String,
        kind: CommandPaletteResultKind
    ) {
        self.id = id
        self.title = title
        self.subtitle = subtitle
        self.providerID = providerID
        self.kind = kind
    }
}

public protocol CommandPaletteProvider: Sendable {
    var id: String { get }
    @MainActor func results(for query: String) -> [CommandPaletteResult]
}

@MainActor
@Observable
public final class CommandPaletteStore {
    public private(set) var providers: [CommandPaletteProvider]
    public var query: String = ""

    public init(providers: [CommandPaletteProvider] = []) {
        self.providers = providers
    }

    public func register(_ provider: CommandPaletteProvider) {
        guard !providers.contains(where: { $0.id == provider.id }) else { return }
        providers.append(provider)
    }

    public var results: [CommandPaletteResult] {
        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
        return providers.flatMap { $0.results(for: trimmed) }
    }
}

/// Prompt templates that match the query, each inserting its body.
public struct PromptTemplatePaletteProvider: CommandPaletteProvider {
    public let id: String
    private let store: PromptTemplateStore

    public init(id: String = "prompt-templates", store: PromptTemplateStore) {
        self.id = id
        self.store = store
    }

    @MainActor
    public func results(for query: String) -> [CommandPaletteResult] {
        store.matching(query).map { template in
            CommandPaletteResult(
                id: "prompt-\(template.id.uuidString)",
                title: "/\(template.command) — \(template.title)",
                subtitle: template.body,
                providerID: id,
                kind: .insertPrompt(body: template.body)
            )
        }
    }
}

/// A fixed list of host actions, filtered by title or subtitle.
public struct StaticActionPaletteProvider: CommandPaletteProvider {
    public struct Action: Sendable {
        public let id: String
        public let title: String
        public let subtitle: String

        public init(id: String, title: String, subtitle: String) {
            self.id = id
            self.title = title
            self.subtitle = subtitle
        }
    }

    public let id: String
    private let actions: [Action]

    public init(id: String, actions: [Action]) {
        self.id = id
        self.actions = actions
    }

    @MainActor
    public func results(for query: String) -> [CommandPaletteResult] {
        let needle = query.trimmingCharacters(in: .whitespacesAndNewlines)
        return actions
            .filter { action in
                needle.isEmpty
                    || action.title.localizedCaseInsensitiveContains(needle)
                    || action.subtitle.localizedCaseInsensitiveContains(needle)
            }
            .map { action in
                CommandPaletteResult(
                    id: action.id,
                    title: action.title,
                    subtitle: action.subtitle,
                    providerID: id,
                    kind: .action(id: action.id)
                )
            }
    }
}
#endif
