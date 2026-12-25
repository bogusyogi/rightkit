#if os(iOS) && canImport(BackgroundTasks)
import Foundation
import os
import RightKitCredentials
import RightKitFS
import RightKitSpeech
import Testing
@testable import RightKitAgentMobile

@MainActor
@Test func theDeviceSyncHostSyncsEveryWorkspaceAndHandsItsSchedulerTheHandler() throws {
    let suite = "rightkit.tests.sync.\(UUID().uuidString)"
    let defaults = try #require(UserDefaults(suiteName: suite))
    let root = FileManager.default.temporaryDirectory.appendingPathComponent(suite, isDirectory: true)
    defer {
        defaults.removePersistentDomain(forName: suite)
        try? FileManager.default.removeItem(at: root)
    }
    let workspaces = LocalWorkspaceStore(
        defaultsKey: "w", unavailableRoot: root, resolveRoot: { root }, defaults: defaults)
    _ = workspaces.create(named: "one")
    let scheduler = BackgroundProcessingScheduler(
        identifier: "test.sync", log: Logger(subsystem: "test", category: "sync"))
    let host = LocalBackgroundGitSyncHost.device(
        enabledKey: "enabled",
        wifiOnlyKey: "wifi",
        labels: LocalBackgroundGitSyncLabels(
            skippedOff: "", skippedNotWiFi: "", skippedLowPower: "", failed: { $0 }, unexpectedResult: "",
            unknownError: "", unknownOutcome: "", cancelled: "", timedOut: "", synced: { "\($0)" }),
        bridge: { fatalError("no engine in this test") },
        git: { fatalError("no Git engine in this test") },
        secrets: { fatalError("no Keychain read in this test") },
        workspaces: { workspaces },
        scheduler: { scheduler })
    #expect(host.workspaceRoots() == workspaces.workspaces.map { workspaces.url(for: $0) })
    #expect(host.workspaceRoots().count == 1)
    host.schedule(false) { _ in true }
    #expect(scheduler.syncHandler != nil)
}
#endif
