import Foundation
import Observation
import RightKitEngineClient

@MainActor
@Observable
public final class StartupModel {
    public var report: AppsAPI.StartupReport?
    public var loading = false
    public var error: String?
    public var isOpen = false

    private let client: AppsClient

    public init(client: AppsClient) {
        self.client = client
    }

    public func toggle() {
        isOpen.toggle()
        if isOpen && report == nil && !loading {
            Task { [weak self] in
                await self?.load()
            }
        }
    }

    public func load() async {
        loading = true
        error = nil
        do {
            report = try await client.startupItems()
        } catch {
            self.error = EngineWire.describe(error)
        }
        loading = false
    }

    public func reveal(_ path: String) async {
        do {
            try await client.reveal(path: path)
        } catch {
            self.error = EngineWire.describe(error)
        }
    }
}

extension AppsAPI {
    /// One startup item with an id that stays unique when a name repeats.
    public struct StartupRow: Identifiable, Sendable {
        public let id: String
        public let item: StartupItem
    }
}

extension AppsAPI.StartupReport {
    /// The items of one scope, in the engine's order.
    public func items(in scope: String) -> [AppsAPI.StartupRow] {
        rows.enumerated().compactMap { index, item in
            item.scope == scope
                ? AppsAPI.StartupRow(id: "\(scope):\(item.kind):\(item.name):\(index)", item: item) : nil
        }
    }
}
