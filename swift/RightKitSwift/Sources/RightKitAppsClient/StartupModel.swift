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
