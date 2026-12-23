import Foundation
import Testing
@testable import RightKitLLM

private enum Provider: String, CaseIterable { case local, one, two }

private func labels() -> TranscriptPolishRun.Labels {
    TranscriptPolishRun.Labels(
        localSuffix: " +local", onDeviceSuffix: " +device", cloudSuffix: " +cloud", onDeviceOutcome: "device",
        cloudOutcome: { "cloud \($0)" }, consentMissingOutcome: { "no permission \($0)" },
        failedOutcome: { "failed \($0)" })
}

#if !os(watchOS)
@Test func onDeviceFailuresCarryTheHostsWording() {
    let profile = OnDevicePolishProfile(
        tokenLimit: 1, newlines: NewlineSentinel(token: "<<N>>"),
        schemas: .init(polish: "a", other: "b"), prompts: .init(polish: "p", prompt: "q", summarize: "s"),
        message: { "\($0)" })
    let mapped = profile.failure(for: OnDeviceModelError.emptyOutput) as? OnDevicePolishFailure
    #expect(mapped == OnDevicePolishFailure(kind: .emptyOutput, message: "emptyOutput"))
    let other = profile.failure(for: CancellationError())
    #expect(other is CancellationError)
}
#endif

@MainActor
@Test func typedProviderSelectionAndCredentials() {
    let suite = NSTemporaryDirectory() + "polish-selection-\(UUID().uuidString)"
    let defaults = UserDefaults(suiteName: suite)!
    defer { defaults.removePersistentDomain(forName: suite) }
    let store = BYOKPolishKeyStore(
        providerIDs: Provider.allCases.map(\.rawValue), defaults: defaults,
        selectedProviderKey: "selected", lastOutcomeKey: "outcome", defaultProvider: "local",
        legacyService: "legacy",
        credentials: .init(
            read: { ["one": "k1", "two": ""][$0] }, write: { _, _ in }, removeEverywhere: { _ in },
            hasCompletedMigration: { true }, migrateLegacyItem: { _, _ in true }, markMigrationComplete: {}))
    #expect(store.selectedProvider(fallback: Provider.local) == .local)
    store.saveSelectedProvider(Provider.two)
    #expect(store.selectedProvider(fallback: Provider.local) == .two)
    #expect(store.credentials(for: Provider.self) { "\($0.rawValue)=\($1)" } == ["one=k1"])
}

@MainActor
@Test func anUnreadableKeyIsNotAMissingOne() {
    struct Locked: Error {}
    let store = BYOKPolishKeyStore(
        providerIDs: ["one", "two", "three"],
        selectedProviderKey: "selected", lastOutcomeKey: "outcome", defaultProvider: "local",
        legacyService: "legacy",
        credentials: .init(
            read: { provider in
                if provider == "one" { throw Locked() }
                return provider == "two" ? "k2" : nil
            },
            write: { _, _ in }, removeEverywhere: { _ in },
            hasCompletedMigration: { true }, migrateLegacyItem: { _, _ in true }, markMigrationComplete: {}))
    #expect(store.keyState(for: "one") == .unreadable)
    #expect(store.keyState(for: "two") == .saved)
    #expect(store.keyState(for: "three") == .missing)
    #expect(store.key(for: "one") == nil)
    #expect(store.savedProviders() == ["two"])
}

@MainActor
@Test func aFailedKeyMoveIsTriedAgainAndADeletedKeyStaysDeleted() throws {
    let suite = NSTemporaryDirectory() + "polish-migration-\(UUID().uuidString)"
    let defaults = UserDefaults(suiteName: suite)!
    defer { defaults.removePersistentDomain(forName: suite) }
    var complete = false
    var failing: Set<String> = ["one", "two"]
    var tried: [String] = []
    let store = BYOKPolishKeyStore(
        providerIDs: ["one", "two", "three"], defaults: defaults,
        selectedProviderKey: "selected", lastOutcomeKey: "outcome", defaultProvider: "local",
        legacyService: "legacy",
        credentials: .init(
            read: { _ in nil }, write: { _, _ in }, removeEverywhere: { _ in },
            hasCompletedMigration: { complete },
            migrateLegacyItem: { _, provider in
                tried.append(provider)
                return !failing.contains(provider)
            },
            markMigrationComplete: { complete = true }))
    store.migrateLegacyKeysIfNeeded()
    #expect(tried == ["one", "two", "three"])
    #expect(!complete)
    try store.deleteKey(for: "one")
    failing = []
    tried = []
    store.migrateLegacyKeysIfNeeded()
    #expect(tried == ["two"])
    #expect(complete)
    tried = []
    store.migrateLegacyKeysIfNeeded()
    #expect(tried.isEmpty)
}

#if canImport(Combine)
@MainActor
@Test func aFailedDeleteIsReportedAsAFailedClear() {
    struct Denied: Error {}
    let store = BYOKPolishKeyStore(
        providerIDs: ["one"],
        selectedProviderKey: "selected", lastOutcomeKey: "outcome", defaultProvider: "local",
        legacyService: "legacy",
        credentials: .init(
            read: { _ in "k1" }, write: { _, _ in }, removeEverywhere: { _ in throw Denied() },
            hasCompletedMigration: { true }, migrateLegacyItem: { _, _ in true }, markMigrationComplete: {}))
    #expect(throws: Denied.self) { try store.deleteKey(for: "one") }
    #expect(throws: Denied.self) { try store.save("", for: "one") }
    let settings = BYOKPolishSettings(store: store, validProviderIDs: ["one"]) { _, outcome in
        switch outcome {
        case .saved: "saved"
        case .cleared: "cleared"
        case .failed: "failed"
        case .clearFailed: "clear failed"
        }
    }
    settings.clear("one")
    #expect(settings.lastMessage == "clear failed")
    #expect(settings.savedProviders == ["one"])
    settings.save(" ", for: "one")
    #expect(settings.lastMessage == "clear failed")
}
#endif

@Test func consentIsAskedOnlyForAnUnapprovedCloudProvider() {
    let flow = CloudPolishConsentFlow<String>(hasConsent: { $0 == "approved" })
    func name(_ decision: CloudPolishConsentFlow<String>.ToggleDecision) -> String {
        switch decision {
        case .ignore: "ignore"
        case .disable: "disable"
        case .enable: "enable"
        case let .ask(provider): "ask \(provider)"
        }
    }
    #expect(name(flow.toggle(to: true, entitled: false, cloud: "new")) == "ignore")
    #expect(name(flow.toggle(to: false, entitled: true, cloud: "new")) == "disable")
    #expect(name(flow.toggle(to: true, entitled: true, cloud: nil)) == "enable")
    #expect(name(flow.toggle(to: true, entitled: true, cloud: "approved")) == "enable")
    #expect(name(flow.toggle(to: true, entitled: true, cloud: "new")) == "ask new")
    #expect(flow.providerToAskAfterSelecting(cloud: "new", enabled: false) == nil)
    #expect(flow.providerToAskAfterSelecting(cloud: "new", enabled: true) == "new")
    #expect(flow.providerToAskAfterSavingKey("new", isSaved: true, isSelected: false) == nil)
    #expect(flow.providerToAskAfterSavingKey("new", isSaved: true, isSelected: true) == "new")
    var order: [String] = []
    CloudPolishConsentFlow<String>.allow(
        "p", grant: { order.append("grant \($0)") }, select: { order.append("select \($0)") },
        enable: { order.append("enable") })
    CloudPolishConsentFlow<String>.keepOnDevice(
        selectOnDevice: { order.append("local") }, enable: { order.append("enable") })
    #expect(order == ["grant p", "select p", "enable", "local", "enable"])
}

@Test func coreTextPolisherFreesResultsAndFallsBack() {
    var freed = 0
    let polisher = CoreTextPolisher(
        route: { _, mode in
            mode.pointee = AITransformMode.summarize.rawValue
            return strdup("routed")
        },
        polish: { _, aggressive in aggressive ? strdup("engine") : nil },
        free: { freed += 1; Foundation.free($0) })
    let routed = polisher.routeAITransform("text")
    #expect(routed.text == "routed")
    #expect(routed.mode == .summarize)
    #expect(polisher.apply("text", aggressive: true) == "engine")
    #expect(polisher.apply("um hello", aggressive: false) == TranscriptPolisher.apply("um hello", mode: .clean))
    #expect(freed == 2)
}

@MainActor
@Test func polishRunRecordsOutcomeAndSuffix() async {
    var saved: [String] = []
    var traced: [String] = []
    func run(_ enabled: Bool, _ route: AIPolishRoute) async -> String {
        let out = await TranscriptPolishRun.run(
            enabled: enabled, isEntitled: { true },
            select: { .init(route: route, providerID: "p", providerName: "Name") },
            local: { "L" }, labels: labels(),
            saveOutcome: { saved.append($0) }, trace: { name, _ in traced.append(name) })
        return out.text + out.suffix
    }
    #expect(await run(false, .localOnly) == "L")
    #expect(await run(true, .localOnly) == "L +local")
    #expect(await run(true, .cloud(hasConsent: { false }, send: { "C" })) == "L +local")
    #expect(await run(true, .cloud(hasConsent: { true }, send: { "C" })) == "C +cloud")
    #expect(await run(true, .onDevice(run: { "D" })) == "D +device")
    #expect(await run(true, .onDevice(run: { throw CancellationError() })) == "L +local")
    #expect(saved.prefix(3) == ["no permission Name", "cloud Name", "device"])
    #expect(saved.last?.hasPrefix("failed ") == true)
    #expect(traced == ["polish_cloud_consent_missing", "polish_ai_failed"])
}

@Test func rewriteModesPickTheirSchemaAndPrompt() {
    let schemas = TranscriptRewriteSchemas(polish: "a", other: "b")
    let prompts = TranscriptRewritePrompts(polish: "p", prompt: "q", summarize: "s")
    let modes: [TranscriptRewriteMode] = [.init(.polish), .init(.prompt), .init(.summarize)]
    #expect(modes.map(\.rawValue) == ["L1", "L2", "L3"])
    #expect(modes.map { schemas[$0] } == ["a", "b", "b"])
    #expect(modes.map { prompts[$0] } == ["p", "q", "s"])
}

@MainActor
@Test func cleanupPipelineSkipsAIForRawTextAndChoosesTheRoute() async {
    let core = CoreTextPolisher(
        route: { _, mode in
            mode.pointee = AITransformMode.prompt.rawValue
            return strdup("routed")
        },
        polish: { _, aggressive in aggressive ? strdup("aggressive") : strdup("plain") },
        free: { Foundation.free($0) })
    let pipeline = TranscriptCleanupPipeline(core: core, labels: labels())
    var prepared = 0
    var asked: [String] = []
    func run(_ mode: TranscriptPolishMode, onDeviceID: String?, hasCloud: Bool) async -> String {
        let out = await pipeline.polish("text", mode: mode, prepare: {
            prepared += 1
            return .init(
                advancedCleanup: false, aiEnabled: true, isEntitled: { true },
                select: { source, rewrite in
                    asked.append("\(source) \(rewrite.rawValue)")
                    return .choose(onDeviceID: onDeviceID, onDevice: { "D" }, cloud: {
                        hasCloud ? .init(providerID: "c", providerName: "C", hasConsent: { true }, send: { "sent" }) : nil
                    })
                },
                saveOutcome: { _ in })
        }, trace: { _, _ in })
        return out.text + out.suffix
    }
    #expect(await run(.raw, onDeviceID: "d", hasCloud: true) == TranscriptPolisher.apply("text", mode: .raw))
    #expect(prepared == 0)
    #expect(await run(.clean, onDeviceID: "d", hasCloud: true) == "D +device")
    #expect(await run(.clean, onDeviceID: nil, hasCloud: true) == "sent +cloud")
    #expect(await run(.polish, onDeviceID: nil, hasCloud: false) == "plain +local")
    #expect(asked == ["routed L2", "routed L2", "routed L2"])
}
