#if os(iOS) || os(macOS)
import Foundation
import RightKitCredentials
import RightKitOAuth
import Testing
@testable import RightKitCloudProviders

private struct StubCloudflareOAuthClient: CloudflareOAuthClientProtocol {
    var authorizeError: (any Error)?

    func authorize() async throws -> CloudflareOAuthCredential {
        if let authorizeError { throw authorizeError }
        throw CancellationError()
    }

    func refresh(_ credential: CloudflareOAuthCredential) async throws -> CloudflareOAuthCredential {
        credential
    }

    func revoke(_ credential: CloudflareOAuthCredential) async {}
}

@Suite struct CloudProvidersTests {
    @Test func cloudflareOAuthDefaultScopesAndClientIDValidation() throws {
        // Cloudflare's OAuth registry expects its canonical scope ids.
        #expect(CloudflareOAuth.defaultScopes.contains("workers-scripts.write"))
        #expect(CloudflareOAuth.defaultScopes.contains("page.write"))
        #expect(CloudflareOAuth.defaultScopes.contains("d1.write"))
        #expect(CloudflareOAuth.defaultScopes.contains("workers-r2.write"))
        #expect(CloudflareOAuth.defaultScopes.contains("offline_access"))

        #expect(try CloudflareOAuth.validClientID("  cf-client-123 \n") == "cf-client-123")
        #expect(throws: CloudflareOAuthFailure.message("Cloudflare login is not configured in this build.")) {
            _ = try CloudflareOAuth.validClientID("   ")
        }
        #expect(throws: CloudflareOAuthFailure.message("Cloudflare login is not configured in this build.")) {
            _ = try CloudflareOAuth.validClientID("$(CLOUDFLARE_CLIENT_ID)")
        }
    }

    @Test func cloudflareOAuthBuildsCredentialAndMapsErrors() throws {
        let obtained = Date(timeIntervalSince1970: 1_700_000_000)
        let tokens = TokenSet(
            accessToken: "acc-1",
            expiresIn: 3600,
            refreshToken: "ref-1",
            scope: nil,
            obtainedAt: obtained
        )
        let cred = try CloudflareOAuth.credential(from: tokens, fallbackScopes: ["page.write", "offline_access"])
        #expect(cred.accessToken == "acc-1")
        #expect(cred.refreshToken == "ref-1")
        #expect(cred.expiresAt == obtained.addingTimeInterval(3600))
        #expect(cred.scopes == ["page.write", "offline_access"])

        let explicit = TokenSet(
            accessToken: "acc-2",
            expiresIn: 600,
            refreshToken: "ref-2",
            scope: "d1.write offline_access",
            obtainedAt: obtained
        )
        let credExplicit = try CloudflareOAuth.credential(from: explicit)
        #expect(credExplicit.scopes == ["d1.write", "offline_access"])

        #expect(throws: CloudflareOAuthFailure.message("Cloudflare returned no access token.")) {
            _ = try CloudflareOAuth.credential(from: TokenSet(accessToken: "", refreshToken: "ref"))
        }
        #expect(throws: CloudflareOAuthFailure.message("Cloudflare returned no refresh token.")) {
            _ = try CloudflareOAuth.credential(from: TokenSet(accessToken: "acc", refreshToken: nil))
        }

        #expect(CloudflareOAuth.failure(.cancelled) == .canceled("Cloudflare login was cancelled."))
        #expect(
            CloudflareOAuth.failure(.provider(status: 400, error: "bad_scope", description: "invalid+scope+id"))
                == .message("invalid scope id")
        )
        #expect(CloudflareOAuth.failure(.needsReauth) == .message("Cloudflare sign-in expired. Sign in again."))
        #expect(CloudflareOAuth.failure(.callback("state mismatch")) == .message("Cloudflare login response was rejected: state mismatch."))
        #expect(CloudflareOAuth.failure(.invalidConfig("bad url")) == .message("Cloudflare login is misconfigured: bad url."))
    }

    @Test func cloudflareOAuthClientRespectsCustomScopes() throws {
        let oauth = CloudflareOAuth(
            redirectURI: URL(string: "myapp://oauth/callback")!,
            logSubsystem: "com.orthiclabs.tests",
            scopes: ["page.write", "offline_access"],
            clientID: { "client-abc" }
        )
        let client = try oauth.client()
        #expect(client.config.clientID == "client-abc")
        #expect(client.config.scopes == ["page.write", "offline_access"])
        #expect(client.config.redirectURI.absoluteString == "myapp://oauth/callback")
    }

    @MainActor
    @Test func cloudflareAccountStoreSelectionTunnelValidationAndFailClosedDisconnect() async throws {
        let suite = "rightkit.tests.cloudflare.\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        defaults.set(false, forKey: "bio-required")

        let unreachable = SecretStore(service: "")
        let store = CloudflareAccountStore(
            defaultsPrefix: "cf.",
            secrets: unreachable,
            oauthClient: StubCloudflareOAuthClient(authorizeError: CloudflareFailure("auth refused")),
            defaults: defaults
        )

        // Blank id is ignored; valid id trims whitespace and persists.
        store.selectAccount(id: "   ")
        #expect(!store.isConnected)
        #expect(store.accountID == nil)

        store.selectAccount(id: "  acct-42  ")
        #expect(store.isConnected)
        #expect(store.accountID == "acct-42")
        #expect(defaults.bool(forKey: "cf.connected"))
        #expect(defaults.string(forKey: "cf.account-id") == "acct-42")

        // Tunnel hostname validation rejects empty, scheme-bearing, path-bearing, and whitespace inputs.
        let gate = AppLockGate(requireBiometricsKey: "bio-required", defaults: defaults)
        for badHost in ["", "   ", "https://app.example.com", "app.example.com/path", "app example.com"] {
            do {
                _ = try await store.tunnelConfiguration(gate: gate, publicHostname: badHost)
                Issue.record("expected invalid hostname rejection for \(badHost)")
            } catch {
                #expect(error.localizedDescription.contains("Cloudflare DNS hostname"))
            }
        }

        // Disconnect stays connected with lastError when Keychain deletion fails.
        store.disconnect()
        #expect(store.isConnected)
        #expect(store.lastError != nil)

        // SignInModel reports its own failure ahead of store.lastError.
        let signInModel = CloudflareSignInModel()
        #expect(signInModel.notice(store) == store.lastError)
        await signInModel.signIn(store, gate: gate)
        #expect(!signInModel.isSigningIn)
        #expect(signInModel.error == "auth refused")
        #expect(signInModel.notice(store) == "auth refused")
    }

    @MainActor
    @Test func flyioConnectorValidationPersistenceFormattingAndConnectModel() async throws {
        let suite = "rightkit.tests.flyio.\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }

        let unreachable = SecretStore(service: "")
        let fly = LocalFlyioConnector(defaultsPrefix: "fly.", secrets: unreachable, defaults: defaults)
        #expect(!fly.isConnected)
        #expect(fly.selectedSize == "shared-cpu-1x")

        do {
            try await fly.connect(apiToken: "   ", orgSlug: "personal")
            Issue.record("expected blank token rejection")
        } catch {
            #expect(error.localizedDescription.contains("API token"))
        }

        do {
            try await fly.connect(apiToken: "fly_tok", orgSlug: "  ")
            Issue.record("expected blank org rejection")
        } catch {
            #expect(error.localizedDescription.contains("org slug"))
        }

        fly.selectApp("my-app")
        fly.selectRegion("sjc")
        fly.selectSize("shared-cpu-2x")
        let reloaded = LocalFlyioConnector(defaultsPrefix: "fly.", secrets: unreachable, defaults: defaults)
        #expect(reloaded.selectedAppName == "my-app")
        #expect(reloaded.selectedRegion == "sjc")
        #expect(reloaded.selectedSize == "shared-cpu-2x")

        // Model formatting helpers.
        let volumeWithSize = try JSONDecoder().decode(
            FlyioVolume.self,
            from: Data(#"{"id":"vol_1","name":"data","region":"sjc","size_gb":10}"#.utf8)
        )
        #expect(volumeWithSize.label(unknownSize: "unknown") == "data — 10 GiB")
        let volumeFallback = try JSONDecoder().decode(
            FlyioVolume.self,
            from: Data(#"{"id":"vol_2"}"#.utf8)
        )
        #expect(volumeFallback.label(unknownSize: "unknown") == "vol_2 — unknown")

        let machine = try JSONDecoder().decode(
            FlyioMachine.self,
            from: Data(#"{"id":"m_1","name":"worker","state":"started","region":"iad"}"#.utf8)
        )
        #expect(machine.displayName == "worker")
        #expect(machine.status(unknownState: "unknown", unsetRegion: "unset") == "started · iad")

        let unnamedMachine = try JSONDecoder().decode(
            FlyioMachine.self,
            from: Data(#"{"id":"m_2"}"#.utf8)
        )
        #expect(unnamedMachine.displayName == "m_2")
        #expect(unnamedMachine.status(unknownState: "unknown", unsetRegion: "unset") == "unknown · unset")

        // FlyioConnectModel guards and error precedence.
        let form = FlyioConnectModel()
        #expect(!form.canConnect)
        form.apiToken = "tok"
        #expect(!form.canConnect)
        form.orgSlug = "personal"
        #expect(form.canConnect)
    }
}
#endif
