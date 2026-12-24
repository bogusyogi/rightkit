import Foundation
import Observation
import RightKitEngineClient

@MainActor
@Observable
public final class AppDetailModel {
    public enum Status: Sendable {
        case loading
        case done
        case failed
    }

    /// The engine's leftover locations, in the order they are listed.
    public static let locations = [
        "Application",
        "User Library",
        "System Library",
        "Your app data",
        "Shared app data",
        "Installer receipt",
    ]

    public let app: AppsAPI.Entry

    public var items: [AppsAPI.Related]
    public var background: [AppsAPI.Background] = []
    public var receipts: [String] = []
    public var picked: Set<String>
    public var status = Status.loading
    public var leftoverError: String?
    public var confirmOpen = false
    public var busy = false
    public var result: AppsAPI.UninstallResult?
    public var error: String?
    public var aboutOpen = false

    private let client: AppsClient
    private let copy: AppsCopy
    @ObservationIgnored private var touched: Set<String> = []

    public init(app: AppsAPI.Entry, client: AppsClient, copy: AppsCopy) {
        self.app = app
        self.client = client
        self.copy = copy
        items = [Self.bundleRow(app, copy: copy)]
        picked = AppsRules.initialPicks(app)
    }

    private static func bundleRow(_ app: AppsAPI.Entry, copy: AppsCopy) -> AppsAPI.Related {
        AppsRules.bundleRow(app, label: copy.bundleLabel, location: "Application", reason: copy.bundleReason)
    }

    public func prepareToOpen() {
        result = nil
        error = nil
        leftoverError = nil
        confirmOpen = false
        busy = false
        status = .loading
    }

    public func load() async {
        status = .loading
        leftoverError = nil
        do {
            let detail = try await client.detail(path: app.path)
            merge(detail)
            status = .done
        } catch {
            leftoverError = EngineWire.describe(error)
            status = .failed
        }
    }

    private func merge(_ detail: AppsAPI.Detail) {
        items = AppsRules.merged(items: detail.items, bundle: Self.bundleRow(app, copy: copy), appPath: app.path)
        let auto = items.filter { $0.preselected && !touched.contains($0.path) }.map(\.path)
        picked.formUnion(auto)
        background = AppsRules.uniqueBackground(detail.background)
        receipts = AppsRules.uniqueReceipts(detail.receipts)
    }

    public var visible: [AppsAPI.Related] {
        AppsRules.visible(items: items, appPath: app.path)
    }

    public var pickedVisible: [AppsAPI.Related] {
        visible.filter { picked.contains($0.path) }
    }

    public var totalBytes: Int64 {
        AppsRules.totalBytes(pickedVisible)
    }

    public var adminPicked: Int {
        AppsRules.adminCount(pickedVisible)
    }

    public func rows(in location: String) -> [AppsAPI.Related] {
        visible.filter { $0.location == location }
    }

    public func isAllPicked(_ rows: [AppsAPI.Related]) -> Bool {
        rows.allSatisfy { picked.contains($0.path) }
    }

    public func set(_ paths: [String], on: Bool) {
        for path in paths { touched.insert(path) }
        if on {
            picked.formUnion(paths)
        } else {
            picked.subtract(paths)
        }
    }

    public func toggle(_ path: String) {
        set([path], on: !picked.contains(path))
    }

    public var confirmTitle: String {
        copy.confirmTitle(app.name, pickedVisible.count)
    }

    public var confirmMessage: String {
        copy.confirmMessage(
            AppsUninstallSummary(
                appName: app.name, totalBytes: totalBytes, running: app.running, adminCount: adminPicked))
    }

    public var confirmLabel: String {
        copy.confirmLabel
    }

    public func uninstall() async {
        confirmOpen = false
        busy = true
        error = nil
        defer { busy = false }
        do {
            let outcome = try await client.uninstall(
                path: app.path,
                bundleId: app.bundleId,
                items: pickedVisible.map(\.path)
            )
            result = outcome
            let gone = Set(outcome.moved.map(\.path))
            items.removeAll { gone.contains($0.path) }
            picked = []
        } catch {
            self.error = EngineWire.describe(error)
        }
    }

    public func reveal(_ path: String) async {
        do {
            try await client.reveal(path: path)
        } catch {
            self.error = EngineWire.describe(error)
        }
    }
}
