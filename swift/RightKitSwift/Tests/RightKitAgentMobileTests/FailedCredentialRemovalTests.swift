// A key that could not be deleted stays listed: the user must not be told it is gone. A store with no
// service name has no Keychain to reach, so every deletion here fails.
#if os(iOS) || os(macOS)
import Foundation
import RightKitCloudProviders
import RightKitCredentials
import RightKitGitHub
import RightKitLLM
import Testing
@testable import RightKitAgentMobile

private struct NoSignIn: CloudflareOAuthClientProtocol {
    func authorize() async throws -> CloudflareOAuthCredential { throw CancellationError() }
    func refresh(_ credential: CloudflareOAuthCredential) async throws -> CloudflareOAuthCredential { credential }
    func revoke(_ credential: CloudflareOAuthCredential) async {}
}

@MainActor
@Suite struct FailedCredentialRemovalTests {
    private let unreachable = SecretStore(service: "")
    private let suite = "rightkit.tests.removal.\(UUID().uuidString)"
    private let defaults: UserDefaults

    init() throws {
        defaults = try #require(UserDefaults(suiteName: suite))
    }

    @Test func aConnectionWhoseTokenIsStillStoredStaysConnected() {
        defer { defaults.removePersistentDomain(forName: suite) }
        for prefix in ["github.", "cloudflare.", "fly."] { defaults.set(true, forKey: prefix + "connected") }

        let github = GitHubAccountStore(
            defaultsPrefix: "github.", secrets: unreachable, clientID: { "" }, defaults: defaults)
        github.disconnect()
        #expect(github.isConnected)
        #expect(github.lastError != nil)

        let cloudflare = CloudflareAccountStore(
            defaultsPrefix: "cloudflare.", secrets: unreachable, oauthClient: NoSignIn(), defaults: defaults)
        cloudflare.disconnect()
        #expect(cloudflare.isConnected)
        #expect(cloudflare.lastError != nil)

        let fly = LocalFlyioConnector(defaultsPrefix: "fly.", secrets: unreachable, defaults: defaults)
        fly.disconnect()
        #expect(fly.isConnected)
        #expect(fly.lastError != nil)

        for prefix in ["github.", "cloudflare.", "fly."] { #expect(defaults.bool(forKey: prefix + "connected")) }
    }

    @Test func anAccountOrServerWhoseKeyIsStillStoredStaysListed() throws {
        defer { defaults.removePersistentDomain(forName: suite) }
        let account = ProviderAccount(
            label: "Provider", wireProtocol: .openai, baseURL: "https://example.invalid", model: "m")
        defaults.set(try JSONEncoder().encode([account]), forKey: "accounts")
        let providers = ProviderAccountStore(
            defaultsKey: "accounts", unlockReason: { _ in "" }, defaults: defaults, secrets: unreachable)
        providers.remove(account)
        #expect(providers.accounts.map(\.id) == [account.id])
        #expect(providers.lastError != nil)

        let server = MCPServerConfig(name: "s", endpoint: "https://example.invalid")
        defaults.set(try JSONEncoder().encode([server]), forKey: "connectors")
        let connectors = LocalMCPConnectorStore(
            configsKey: "connectors", secrets: MCPSecretStore(service: ""),
            sessionSecrets: SessionSecretsStore(service: suite, defaults: defaults),
            messages: MCPConnectorMessages(
                fieldsRequired: "", endpointNotAllowed: "", nameTaken: "",
                secretUnavailable: { $0 }, unlockReason: ""),
            defaults: defaults)
        connectors.removeServer(serverId: server.id)
        #expect(connectors.servers.map(\.id) == [server.id])
    }
}
#endif
