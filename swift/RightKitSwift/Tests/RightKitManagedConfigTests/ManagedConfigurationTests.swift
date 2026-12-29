import Foundation
import Testing
@testable import RightKitManagedConfig

@Suite struct ManagedConfigurationTests {
    @Test func infoPlistFlagRecognisesBooleansAndTruthyStringsOnly() {
        #expect(InfoPlistFlag.isOn("flag", in: ["flag": true]))
        #expect(!InfoPlistFlag.isOn("flag", in: ["flag": false]))
        #expect(InfoPlistFlag.isOn("flag", in: ["flag": "yes"]))
        #expect(InfoPlistFlag.isOn("flag", in: ["flag": "  TRUE  "]))
        #expect(InfoPlistFlag.isOn("flag", in: ["flag": "1"]))
        #expect(!InfoPlistFlag.isOn("flag", in: ["flag": "no"]))
        #expect(!InfoPlistFlag.isOn("flag", in: ["flag": "0"]))
        #expect(!InfoPlistFlag.isOn("flag", in: ["flag": "2"]))
        #expect(!InfoPlistFlag.isOn("flag", in: ["flag": 1]))
        #expect(!InfoPlistFlag.isOn("missing", in: [:]))
    }

    @Test func strictDecodingRejectsUnknownAndSecretFields() throws {
        let validJSON = Data("""
        {
          "presets": [
            {
              "kind": "provider-base-url",
              "displayName": "Gateway",
              "endpoint": "https://api.example.com/v1",
              "secretSlotKind": "provider-api-key",
              "secretSlotID": "corp-gw"
            }
          ]
        }
        """.utf8)
        let decoded = try JSONDecoder().decode(ManagedConfigurationPayload.self, from: validJSON)
        #expect(decoded.presets.count == 1)
        #expect(decoded.presets[0].id == "provider-base-url::api.example.com")

        let extraPresetField = Data("""
        {
          "presets": [
            {
              "kind": "provider-base-url",
              "displayName": "Gateway",
              "endpoint": "https://api.example.com/v1",
              "apiKey": "leaked-secret"
            }
          ]
        }
        """.utf8)
        #expect(throws: DecodingError.self) {
            _ = try JSONDecoder().decode(ManagedConfigurationPayload.self, from: extraPresetField)
        }

        let extraTopLevelField = Data("""
        {
          "presets": [],
          "extra": true
        }
        """.utf8)
        #expect(throws: DecodingError.self) {
            _ = try JSONDecoder().decode(ManagedConfigurationPayload.self, from: extraTopLevelField)
        }
    }

    @Test func validatorEnforcesHTTPSNoCredentialsNoSecretQueriesAndPairedSecretSlots() {
        let valid = ManagedConnectionPreset(
            kind: .providerBaseURL,
            displayName: "  Corp Gateway  ",
            endpoint: "https://gateway.example.com/v1?region=us",
            secretSlotKind: " provider-api-key ",
            secretSlotID: " slot-1 "
        )
        let normalized = ManagedConfigurationValidator.validate(valid)
        #expect(normalized?.displayName == "Corp Gateway")
        #expect(normalized?.secretSlotKind == "provider-api-key")
        #expect(normalized?.secretSlotID == "slot-1")

        // Rejects blank name, non-HTTPS, userinfo, secret query keys, and half-specified secret slots.
        let rejected: [ManagedConnectionPreset] = [
            ManagedConnectionPreset(kind: .providerBaseURL, displayName: "   ", endpoint: "https://gateway.example.com"),
            ManagedConnectionPreset(kind: .providerBaseURL, displayName: "HTTP", endpoint: "http://gateway.example.com"),
            ManagedConnectionPreset(kind: .providerBaseURL, displayName: "UserInfo", endpoint: "https://user:pass@gateway.example.com"),
            ManagedConnectionPreset(kind: .providerBaseURL, displayName: "TokenQuery", endpoint: "https://gateway.example.com?api_key=abc"),
            ManagedConnectionPreset(kind: .providerBaseURL, displayName: "AuthQuery", endpoint: "https://gateway.example.com?Authorization=xyz"),
            ManagedConnectionPreset(kind: .providerBaseURL, displayName: "MissingSlotID", endpoint: "https://gateway.example.com", secretSlotKind: "provider-api-key", secretSlotID: nil),
            ManagedConnectionPreset(kind: .providerBaseURL, displayName: "BlankSlotID", endpoint: "https://gateway.example.com", secretSlotKind: "provider-api-key", secretSlotID: "  "),
        ]
        for candidate in rejected {
            #expect(ManagedConfigurationValidator.validate(candidate) == nil)
        }
    }

    @Test func validateAndDedupKeepsFirstValidPresetPerCaseInsensitiveHost() {
        let invalid = ManagedConnectionPreset(kind: .providerBaseURL, displayName: "Bad", endpoint: "http://one.example.com")
        let first = ManagedConnectionPreset(kind: .providerBaseURL, displayName: "Primary", endpoint: "https://ONE.Example.com/a")
        let duplicate = ManagedConnectionPreset(kind: .providerBaseURL, displayName: "Duplicate", endpoint: "https://one.example.com/b")
        let second = ManagedConnectionPreset(kind: .providerBaseURL, displayName: "Secondary", endpoint: "https://two.example.com")

        let result = ManagedConfigurationValidator.validateAndDedup([invalid, first, duplicate, second])
        #expect(result.map(\.displayName) == ["Primary", "Secondary"])
    }

    @MainActor
    @Test func providerReadsLegacyDefaultsAndPrefersDeclarativeUpdatesOnSameHost() async throws {
        let suite = "rightkit.tests.managedconfig.\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }

        let legacyPayload: [String: Any] = [
            "presets": [
                [
                    "kind": "provider-base-url",
                    "displayName": "Legacy Gateway",
                    "endpoint": "https://gw.example.com/legacy",
                ],
                [
                    "kind": "provider-base-url",
                    "displayName": "Legacy Only",
                    "endpoint": "https://legacy.example.com",
                ],
            ]
        ]
        defaults.set(legacyPayload, forKey: ManagedConfigurationProvider.legacyChannelKey)

        let (stream, continuation) = AsyncStream<ManagedConfigurationPayload?>.makeStream()
        let provider = ManagedConfigurationProvider(defaults: defaults, declarativeUpdates: stream)

        #expect(provider.hasManagedConfiguration)
        #expect(provider.preset(kind: .providerBaseURL, host: "gw.example.com")?.displayName == "Legacy Gateway")
        #expect(provider.preset(kind: .providerBaseURL, host: "legacy.example.com")?.displayName == "Legacy Only")

        let declarative = ManagedConfigurationPayload(presets: [
            ManagedConnectionPreset(
                kind: .providerBaseURL,
                displayName: "Declarative Gateway",
                endpoint: "https://gw.example.com/declarative"
            )
        ])
        continuation.yield(declarative)
        continuation.finish()

        // Allow the MainActor observation task to consume the yielded payload.
        for _ in 0..<20 where provider.preset(kind: .providerBaseURL, host: "gw.example.com")?.displayName != "Declarative Gateway" {
            await Task.yield()
        }

        #expect(provider.preset(kind: .providerBaseURL, host: "gw.example.com")?.displayName == "Declarative Gateway")
        #expect(provider.preset(kind: .providerBaseURL, host: "legacy.example.com")?.displayName == "Legacy Only")

        // Replacing legacy defaults with an unsafe payload clears legacy presets.
        defaults.set(["presets": [["kind": "provider-base-url", "displayName": "Bad", "endpoint": "https://x.example.com", "secret": "nope"]]], forKey: ManagedConfigurationProvider.legacyChannelKey)
        provider.reload()
        #expect(provider.preset(kind: .providerBaseURL, host: "legacy.example.com") == nil)
        #expect(provider.preset(kind: .providerBaseURL, host: "gw.example.com")?.displayName == "Declarative Gateway")
    }
}
