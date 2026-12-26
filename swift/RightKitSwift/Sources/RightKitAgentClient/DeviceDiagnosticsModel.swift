#if !os(watchOS)
import Foundation
import Observation

/// Storage, history and configured-provider checks run on this device.
@MainActor
@Observable
public final class DeviceDiagnosticsModel {
    public struct Provider: Sendable {
        public var id: String
        public var title: String

        public init(id: String, title: String) {
            self.id = id
            self.title = title
        }
    }

    public struct Messages: Sendable {
        public var storageTitle: String
        public var storagePassed: String
        public var historyTitle: String
        public var historyDetail: @Sendable (_ count: Int) -> String
        public var providersTitle: String
        public var noProvider: String
        public var noProviderHint: String
        public var notChecked: String
        public var connected: @Sendable (_ models: Int) -> String
        public var failed: @Sendable (_ code: Int) -> String
        public var failedHint: String

        public init(
            storageTitle: String,
            storagePassed: String,
            historyTitle: String,
            historyDetail: @escaping @Sendable (_ count: Int) -> String,
            providersTitle: String,
            noProvider: String,
            noProviderHint: String,
            notChecked: String,
            connected: @escaping @Sendable (_ models: Int) -> String,
            failed: @escaping @Sendable (_ code: Int) -> String,
            failedHint: String
        ) {
            self.storageTitle = storageTitle
            self.storagePassed = storagePassed
            self.historyTitle = historyTitle
            self.historyDetail = historyDetail
            self.providersTitle = providersTitle
            self.noProvider = noProvider
            self.noProviderHint = noProviderHint
            self.notChecked = notChecked
            self.connected = connected
            self.failed = failed
            self.failedHint = failedHint
        }
    }

    public private(set) var localChecks: [DiagnosticCheck] = []
    public private(set) var checking = false

    @ObservationIgnored private let messages: Messages
    @ObservationIgnored private let probeText: String

    public init(messages: Messages, probeText: String) {
        self.messages = messages
        self.probeText = probeText
    }

    /// `modelCount` is nil until the user asks for the providers to be contacted.
    public func run(
        conversationCount: Int,
        providers: [Provider],
        modelCount: (@MainActor (_ providerID: String) async throws -> Int)?
    ) async {
        checking = true
        defer { checking = false }
        var results: [DiagnosticCheck] = []
        let probe = FileManager.default.temporaryDirectory
            .appendingPathComponent("rightkit-check-" + UUID().uuidString)
        do {
            defer { try? FileManager.default.removeItem(at: probe) }
            let bytes = Data(probeText.utf8)
            try bytes.write(to: probe, options: .atomic)
            guard try Data(contentsOf: probe) == bytes else { throw CocoaError(.fileReadCorruptFile) }
            results.append(.init(
                id: "storage", title: messages.storageTitle, status: .pass, detail: messages.storagePassed))
        } catch {
            results.append(.init(
                id: "storage", title: messages.storageTitle, status: .fail, detail: error.localizedDescription))
        }
        results.append(.init(id: "history", title: messages.historyTitle, status: .pass,
            detail: messages.historyDetail(conversationCount)))
        if providers.isEmpty {
            results.append(.init(id: "providers", title: messages.providersTitle, status: .warn,
                detail: messages.noProvider, recoveryHint: messages.noProviderHint))
        }
        localChecks = results
        for provider in providers {
            if let modelCount {
                do {
                    let count = try await modelCount(provider.id)
                    results.append(.init(id: provider.id, title: provider.title, status: .pass,
                        detail: messages.connected(count)))
                } catch {
                    results.append(.init(id: provider.id, title: provider.title, status: .fail,
                        detail: messages.failed((error as NSError).code),
                        recoveryHint: messages.failedHint))
                }
            } else {
                results.append(.init(
                    id: provider.id, title: provider.title, status: .warn, detail: messages.notChecked))
            }
            localChecks = results
        }
    }
}

extension DeviceDiagnosticsModel {
    /// The checks on this device, followed by the connection checks when a computer is paired.
    public func checks(
        pairedWith daemon: DaemonConfig?, connection: (DaemonConfig) -> [DiagnosticCheck]
    ) -> [DiagnosticCheck] {
        localChecks + (daemon.map(connection) ?? [])
    }
}

extension Array where Element == DiagnosticCheck {
    /// What a shared report holds: one line per check, without recovery hints.
    public var exportText: String { map { "\($0.title): \($0.detail)" }.joined(separator: "\n") }
}
#endif
