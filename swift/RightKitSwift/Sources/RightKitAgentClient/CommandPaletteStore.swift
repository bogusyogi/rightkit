import Foundation
import Observation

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
