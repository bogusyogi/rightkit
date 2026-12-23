import Foundation
import RightKitEngineClient

public struct AppsUpdateJob: Sendable, Equatable {
    public enum State: Sendable, Equatable {
        case running
        case done
        case failed
        case unconfirmed
    }

    public var state: State
    public var message: String

    public init(state: State, message: String) {
        self.state = state
        self.message = message
    }
}

extension AppsUpdateJob.State {
    /// Maps the engine's job state word. Only "done" and "failed" end a job; anything else is still running.
    public init(wire: String) {
        switch wire {
        case "done": self = .done
        case "failed": self = .failed
        default: self = .running
        }
    }
}

public enum AppsFilter: String, Sendable, Hashable {
    case all
    case unused
    case updates
}

/// The engine calls of the apps section. Method names are the engine's own.
public struct AppsClient: Sendable {
    public let engine: any EngineClient

    public init(engine: any EngineClient) {
        self.engine = engine
    }

    private static let none = Data("{}".utf8)

    public func cached() async throws -> AppsAPI.Cached {
        try await engine.call("apps_cached", EngineEmpty(), as: AppsAPI.Cached.self, timeout: .seconds(15))
    }

    public func refresh() async throws {
        _ = try await engine.call("apps_refresh", params: Self.none, timeout: .seconds(30))
    }

    public func summary(path: String) async throws -> AppsAPI.Entry {
        try await engine.call("app_summary", AppsAPI.PathParams(path: path), as: AppsAPI.Entry.self, timeout: .seconds(30))
    }

    public func detail(path: String) async throws -> AppsAPI.Detail {
        try await engine.call("app_detail", AppsAPI.PathParams(path: path), as: AppsAPI.Detail.self, timeout: .seconds(300))
    }

    public func icons(paths: [String]) async throws -> [String: String] {
        try await engine.call("app_icons", AppsAPI.PathsParams(paths: paths), as: [String: String].self, timeout: .seconds(60))
    }

    public func updatesCached() async throws -> AppsAPI.UpdateReport {
        try await engine.call("apps_updates_cached", EngineEmpty(), as: AppsAPI.UpdateReport.self, timeout: .seconds(15))
    }

    public func updatesRefresh(force: Bool) async throws {
        let body = try JSONEncoder().encode(AppsAPI.ForceParams(force: force))
        _ = try await engine.call("apps_updates_refresh", params: body, timeout: .seconds(30))
    }

    public func update(path: String) async throws -> String {
        try await engine.call("app_update", AppsAPI.PathParams(path: path), as: String.self, timeout: .seconds(60))
    }

    public func startupItems() async throws -> AppsAPI.StartupReport {
        try await engine.call("startup_items", EngineEmpty(), as: AppsAPI.StartupReport.self, timeout: .seconds(60))
    }

    public func uninstall(path: String, bundleId: String?, items: [String]) async throws -> AppsAPI.UninstallResult {
        let params = AppsAPI.UninstallParams(path: path, bundleId: bundleId, items: items)
        return try await engine.call("app_uninstall", params, as: AppsAPI.UninstallResult.self, timeout: .seconds(900))
    }

    public func reveal(path: String) async throws {
        let body = try JSONEncoder().encode(AppsAPI.PathParams(path: path))
        _ = try await engine.call("reveal", params: body, timeout: .seconds(30))
    }
}
