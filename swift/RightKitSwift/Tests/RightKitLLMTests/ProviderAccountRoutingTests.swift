import Foundation
import RightKitCredentials
import Testing
@testable import RightKitLLM

@MainActor @Test func aProviderLeavesWithItsRoutingAndABillingChangeForgetsItsModels() throws {
    // An unsigned test process may not use the Keychain (-34018): the store keeps its secrets in memory.
    setenv("RIGHTKIT_NO_KEYCHAIN", "1", 1)
    let suite = "rightkit.tests.routing.\(UUID().uuidString)"
    let defaults = try #require(UserDefaults(suiteName: suite))
    defer { defaults.removePersistentDomain(forName: suite) }
    let account = ProviderAccount(
        id: "a", label: OpenCodeService.go.label, wireProtocol: .openai, baseURL: OpenCodeService.go.baseURL, model: "m")
    defaults.set(try JSONEncoder().encode([account]), forKey: "accounts")
    let providers = ProviderAccountStore(
        defaultsKey: "accounts", unlockReason: { _ in "" }, defaults: defaults, secrets: SecretStore(service: suite))
    let routing = RoleModelRoutingStore<String>(defaultsKey: "routing", defaults: defaults)

    routing.setCatalog(["m"], for: "a")
    routing.setOpenCodeService(.go, for: account, in: providers)
    #expect(routing.catalog(for: "a") == ["m"])
    routing.setOpenCodeService(.zen, for: account, in: providers)
    #expect(routing.catalog(for: "a").isEmpty)
    #expect(providers.accounts.first?.openCodeService == .zen)

    routing.setCatalog(["m"], for: "a")
    routing.remove(account, from: providers)
    #expect(routing.catalog(for: "a").isEmpty && providers.accounts.isEmpty)
}

@MainActor @Test func anAccountWhoseKeyIsStillStoredKeepsItsRouting() throws {
    let suite = "rightkit.tests.routing.\(UUID().uuidString)"
    let defaults = try #require(UserDefaults(suiteName: suite))
    defer { defaults.removePersistentDomain(forName: suite) }
    let account = ProviderAccount(
        id: "a", label: "Provider", wireProtocol: .openai, baseURL: "https://example.invalid", model: "m")
    defaults.set(try JSONEncoder().encode([account]), forKey: "accounts")
    // A store with no service name has no Keychain to reach, so every deletion fails.
    let providers = ProviderAccountStore(
        defaultsKey: "accounts", unlockReason: { _ in "" }, defaults: defaults, secrets: SecretStore(service: ""))
    let routing = RoleModelRoutingStore<String>(defaultsKey: "routing", defaults: defaults)
    routing.setCatalog(["m"], for: "a")
    routing.remove(account, from: providers)
    #expect(providers.accounts.map(\.id) == ["a"] && providers.lastError != nil)
    #expect(routing.catalog(for: "a") == ["m"])
}

@Test func aModelIsFreeByItsId() {
    #expect(ProviderModelList.isFree("vendor/model:Free"))
    #expect(!ProviderModelList.isFree("vendor/model"))
}
