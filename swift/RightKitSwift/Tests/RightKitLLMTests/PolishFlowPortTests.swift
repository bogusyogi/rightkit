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
        tokenLimit: 1, newlines: NewlineSentinel(token: "<<N>>"), schema: { $0 },
        instructions: { $0 }, message: { "\($0)" })
    let mapped = profile.failure(for: OnDeviceModelError.emptyOutput) as? OnDevicePolishFailure
    #expect(mapped == OnDevicePolishFailure(kind: .emptyOutput, message: "emptyOutput"))
    let other = profile.failure(for: CancellationError())
    #expect(other is CancellationError)
}
#endif

@MainActor
@Test func typedProviderSelectionAndCredentials() {
    let suite = "polish-selection-\(UUID().uuidString)"
    let defaults = UserDefaults(suiteName: suite)!
    defer { defaults.removePersistentDomain(forName: suite) }
    let store = BYOKPolishKeyStore(
        providerIDs: Provider.allCases.map(\.rawValue), defaults: defaults,
        selectedProviderKey: "selected", lastOutcomeKey: "outcome", defaultProvider: "local",
        legacyService: "legacy",
        credentials: .init(
            read: { ["one": "k1", "two": ""][$0] }, write: { _, _ in }, removeEverywhere: { _ in },
            hasCompletedMigration: { true }, migrateLegacyItem: { _, _ in }, markMigrationComplete: {}))
    #expect(store.selectedProvider(fallback: Provider.local) == .local)
    store.saveSelectedProvider(Provider.two)
    #expect(store.selectedProvider(fallback: Provider.local) == .two)
    #expect(store.credentials(for: Provider.self) { "\($0.rawValue)=\($1)" } == ["one=k1"])
}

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
