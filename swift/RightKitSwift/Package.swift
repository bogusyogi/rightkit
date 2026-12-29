// swift-tools-version: 6.1
import PackageDescription

// Shared platform infrastructure for the Right Suite's native Apple apps. It owns licensing,
// diagnostics, artifact install, and QA seams — never app UI, product policy, or brand behavior.
// Foundation/CryptoKit only, except SwiftTerm (MIT), which only RightKitRemoteTerminal links.
let package = Package(
    name: "RightKitSwift",
    platforms: [.iOS(.v17), .macOS(.v14), .watchOS("10.2")],
    products: [
        .library(name: "RightKitLicense", targets: ["RightKitLicense"]),
        .library(name: "RightKitDiagnostics", targets: ["RightKitDiagnostics"]),
        .library(name: "RightKitArtifacts", targets: ["RightKitArtifacts"]),
        .library(name: "RightKitPurchases", targets: ["RightKitPurchases"]),
        .library(name: "RightKitCloudSync", targets: ["RightKitCloudSync"]),
        .library(name: "RightKitIngestSync", targets: ["RightKitIngestSync"]),
        .library(name: "RightKitStore", targets: ["RightKitStore"]),
        .library(name: "RightKitDebug", targets: ["RightKitDebug"]),
        .library(name: "RightKitImportQueue", targets: ["RightKitImportQueue"]),
        .library(name: "RightKitOnboarding", targets: ["RightKitOnboarding"]),
        .library(name: "RightKitLiveActivity", targets: ["RightKitLiveActivity"]),
        .library(name: "RightKitWatchBridge", targets: ["RightKitWatchBridge"]),
        .library(name: "RightKitSpeech", targets: ["RightKitSpeech"]),
        .library(name: "RightKitIntents", targets: ["RightKitIntents"]),
        .library(name: "RightKitAppleCredentials", targets: ["RightKitAppleCredentials"]),
        .library(name: "RightKitCredentialProvider", targets: ["RightKitCredentialProvider"]),
        .library(name: "RightKitVaultProvider", targets: ["RightKitVaultProvider"]),
        .library(name: "RightKitVaultProviderFFI", targets: ["RightKitVaultProviderFFI"]),
        .library(name: "RightKitMeshLink", targets: ["RightKitMeshLink"]),
        .library(name: "RightKitAgentMeshLink", targets: ["RightKitAgentMeshLink"]),
        .library(name: "RightKitOverlay", targets: ["RightKitOverlay"]),
        .library(name: "RightKitActionChannel", targets: ["RightKitActionChannel"]),
        .library(name: "RightKitMenuBarHelper", targets: ["RightKitMenuBarHelper"]),
        .library(name: "RightKitDictationPill", targets: ["RightKitDictationPill"]),
        .library(name: "RightKitPillCABI", targets: ["RightKitPillCABI"]),
        .library(name: "RightKitVoiceCommand", targets: ["RightKitVoiceCommand"]),
        .library(name: "RightKitDictationCapture", targets: ["RightKitDictationCapture"]),
        .library(name: "RightKitDictationLifecycle", targets: ["RightKitDictationLifecycle"]),
        .library(name: "RightKitUIKitHost", targets: ["RightKitUIKitHost"]),
        .library(name: "RightKitWatch", targets: ["RightKitWatch"]),
        .library(name: "RightKitUI", targets: ["RightKitUI"]),
        .library(name: "RightKitDesign", targets: ["RightKitDesign"]),
        .library(name: "RightKitDB", targets: ["RightKitDB"]),
        .library(name: "RightKitFS", targets: ["RightKitFS"]),
        .library(name: "RightKitIngest", targets: ["RightKitIngest"]),
        .library(name: "RightKitCredentials", targets: ["RightKitCredentials"]),
        .library(name: "RightKitAccessibility", targets: ["RightKitAccessibility"]),
        .library(name: "RightKitWindowControl", targets: ["RightKitWindowControl"]),
        .library(name: "RightKitRemoteDesktopHost", targets: ["RightKitRemoteDesktopHost"]),
        .library(name: "RightKitTextExpansion", targets: ["RightKitTextExpansion"]),
        .library(name: "RightKitPrivilegedTrash", targets: ["RightKitPrivilegedTrash"]),
        .library(name: "RightKitFinderMenu", targets: ["RightKitFinderMenu"]),
        .library(name: "RightKitDiskImage", targets: ["RightKitDiskImage"]),
        .library(name: "RightKitHotkeys", targets: ["RightKitHotkeys"]),
        .library(name: "RightKitAudio", targets: ["RightKitAudio"]),
        .library(name: "RightKitTTS", targets: ["RightKitTTS"]),
        .library(name: "RightKitHTTP", targets: ["RightKitHTTP"]),
        .library(name: "RightKitLLM", targets: ["RightKitLLM"]),
        .library(name: "RightKitUpdate", targets: ["RightKitUpdate"]),
        .library(name: "RightKitOAuth", targets: ["RightKitOAuth"]),
        .library(name: "RightKitAccount", targets: ["RightKitAccount"]),
        .library(name: "RightKitHelperProtocol", targets: ["RightKitHelperProtocol"]),
        .library(name: "RightKitSystem", targets: ["RightKitSystem"]),
        .library(name: "RightKitNotifications", targets: ["RightKitNotifications"]),
        .library(name: "RightKitHealth", targets: ["RightKitHealth"]),
        .library(name: "RightKitAgentSessions", targets: ["RightKitAgentSessions"]),
        .library(name: "RightKitLauncher", targets: ["RightKitLauncher"]),
        .library(name: "RightKitClipboardStore", targets: ["RightKitClipboardStore"]),
        .library(name: "RightKitAIUsage", targets: ["RightKitAIUsage"]),
        .library(name: "RightKitEngineClient", targets: ["RightKitEngineClient"]),
        .library(name: "RightKitEngine", targets: ["RightKitEngine"]),
        .library(name: "RightKitHub", targets: ["RightKitHub"]),
        .library(name: "RightKitHubQA", targets: ["RightKitHubQA"]),
        .library(name: "RightKitSend", targets: ["RightKitSend"]),
        .library(name: "RightKitJobQueue", targets: ["RightKitJobQueue"]),
        .library(name: "RightKitCLIProtocol", targets: ["RightKitCLIProtocol"]),
        .library(name: "RightKitURLPolicy", targets: ["RightKitURLPolicy"]),
        .library(name: "RightKitManagedConfig", targets: ["RightKitManagedConfig"]),
        .library(name: "RightKitToolHosts", targets: ["RightKitToolHosts"]),
        .library(name: "RightKitCloudProviders", targets: ["RightKitCloudProviders"]),
        .library(name: "RightKitGitHub", targets: ["RightKitGitHub"]),
        .library(name: "RightKitAgentMobile", targets: ["RightKitAgentMobile"]),
        .library(name: "RightKitDaemonClient", targets: ["RightKitDaemonClient"]),
        .library(name: "RightKitAgentClient", targets: ["RightKitAgentClient"]),
        .library(name: "RightKitTranscriptContent", targets: ["RightKitTranscriptContent"]),
        .library(name: "RightKitFileBrowser", targets: ["RightKitFileBrowser"]),
        .library(name: "RightKitFileProvider", targets: ["RightKitFileProvider"]),
        .library(name: "RightKitApprovals", targets: ["RightKitApprovals"]),
        .library(name: "RightKitPresentation", targets: ["RightKitPresentation"]),
        .library(name: "RightKitStorageClient", targets: ["RightKitStorageClient"]),
        .library(name: "RightKitMonitorClient", targets: ["RightKitMonitorClient"]),
        .library(name: "RightKitMemoryClient", targets: ["RightKitMemoryClient"]),
        .library(name: "RightKitInboxClient", targets: ["RightKitInboxClient"]),
        .library(name: "RightKitActivityClient", targets: ["RightKitActivityClient"]),
        .library(name: "RightKitAppsClient", targets: ["RightKitAppsClient"]),
        .library(name: "RightKitSettingsModel", targets: ["RightKitSettingsModel"]),
        .library(name: "RightKitMeshClient", targets: ["RightKitMeshClient"]),
        .library(name: "RightKitAssistantClient", targets: ["RightKitAssistantClient"]),
        .library(name: "RightKitAgentLoop", targets: ["RightKitAgentLoop"]),
        .library(name: "RightKitRemoteDesktopViewer", targets: ["RightKitRemoteDesktopViewer"]),
        .library(name: "RightKitRemoteTerminal", targets: ["RightKitRemoteTerminal"]),
        // macOS CloudKit helper for rightkit-sync (rightkit#1302). Apps build it with
        // `swift build --product rightkit-cloudkit-helper`; the body is compiled on macOS only.
        .executable(name: "rightkit-cloudkit-helper", targets: ["rightkit-cloudkit-helper"]),
    ],
    dependencies: [
        .package(url: "https://github.com/migueldeicaza/SwiftTerm", exact: "1.10.0"),
    ],
    targets: [
        // Keychain-backed secret store (namespace = service, key = account); RightKitLicense persists through it.
        .target(name: "RightKitCredentials"),
        .testTarget(name: "RightKitCredentialsTests", dependencies: ["RightKitCredentials"]),
        .target(name: "RightKitLicense", dependencies: ["RightKitCredentials"]),
        .target(name: "RightKitDiagnostics"),
        .testTarget(name: "RightKitDiagnosticsTests", dependencies: ["RightKitDiagnostics"]),
        // zlib comes from the platform SDK; no third-party dependency enters the registry archive.
        .target(name: "RightKitArtifacts", linkerSettings: [.linkedLibrary("z")]),
        .testTarget(name: "RightKitArtifactsTests", dependencies: ["RightKitArtifacts"]),
        .testTarget(
            name: "RightKitLicenseTests",
            dependencies: ["RightKitLicense", "RightKitCredentials"],
            resources: [.process("Contracts")],
        ),
        // StoreKit 2 purchases, entitlement ledger, and the bridge into RightKitLicense access.
        .target(name: "RightKitPurchases", dependencies: ["RightKitAppleCredentials", "RightKitLicense"]),
        .testTarget(
            name: "RightKitPurchasesTests",
            dependencies: ["RightKitPurchases", "RightKitLicense", "RightKitAppleCredentials"],
            resources: [.copy("StoreKit/RightKitPurchasesTests.storekit")],
        ),
        // Generic CloudKit record sync plus the transcript history adapter; Foundation/CloudKit/Network only.
        .target(name: "RightKitCloudSync", dependencies: ["RightKitStore"]),
        .testTarget(name: "RightKitCloudSyncTests", dependencies: ["RightKitCloudSync", "RightKitStore"]),
        // Transcript library and phone -> Mac queue sync of a desktop ingestion app, and its synced-credential switch.
        .target(name: "RightKitIngestSync", dependencies: ["RightKitCloudSync", "RightKitAppleCredentials", "RightKitLicense", "RightKitIngest"], swiftSettings: [.swiftLanguageMode(.v5)]),
        .testTarget(name: "RightKitIngestSyncTests", dependencies: ["RightKitIngestSync", "RightKitIngest", "RightKitCloudSync", "RightKitFS"], swiftSettings: [.swiftLanguageMode(.v5)]),
        // App Group primitives, share-extension intake queue, Live Activity lifecycle, WatchConnectivity
        // delivery ledger. Foundation-only (ActivityKit/WatchConnectivity guarded by canImport).
        .target(name: "RightKitStore", dependencies: ["RightKitFS", "RightKitJobQueue"]),
        .testTarget(name: "RightKitStoreTests", dependencies: ["RightKitStore"]),
        // Launch switches, seeding and run state of developer harnesses and design previews; all but the release-safe flag check is DEBUG only.
        .target(name: "RightKitDebug", dependencies: ["RightKitStore"], swiftSettings: [.swiftLanguageMode(.v5)]),
        .target(name: "RightKitImportQueue", dependencies: ["RightKitStore"]),
        .testTarget(name: "RightKitImportQueueTests", dependencies: ["RightKitImportQueue", "RightKitStore"]),
        // Setup flow of an onboarding screen: step restore, microphone check, model actions.
        .target(name: "RightKitOnboarding", dependencies: ["RightKitAudio", "RightKitSpeech", "RightKitStore"]),
        .testTarget(name: "RightKitOnboardingTests", dependencies: ["RightKitOnboarding", "RightKitSpeech", "RightKitStore"]),
        .target(name: "RightKitLiveActivity"),
        .testTarget(name: "RightKitLiveActivityTests", dependencies: ["RightKitLiveActivity"]),
        .target(name: "RightKitWatchBridge"),
        .testTarget(name: "RightKitWatchBridgeTests", dependencies: ["RightKitWatchBridge"]),
        .target(name: "RightKitSpeech", dependencies: ["RightKitAudio", "RightKitArtifacts"], resources: [.copy("Resources/whisper_mel_128.bin")]),
        .testTarget(name: "RightKitSpeechTests", dependencies: ["RightKitSpeech", "RightKitAudio", "RightKitArtifacts"]),
        .target(name: "RightKitIntents", dependencies: ["RightKitStore"]),
        .testTarget(name: "RightKitIntentsTests", dependencies: ["RightKitIntents"]),
        .target(name: "RightKitAppleCredentials"),
        // Extension lifecycle and bounded bridge for an ASCredentialProviderViewController host (rightkit#968). The bridge is tested on iOS; the controller needs a device.
        .target(name: "RightKitCredentialProvider"),
        .testTarget(name: "RightKitCredentialProviderTests", dependencies: ["RightKitCredentialProvider"]),
        // Credential-provider core for the Apple apps: provider vocabulary, WebAuthn answer checks, the strict origin parser,
        // identity-store sync, the engine backend, enrolment and the extension controller. Hosts supply names, wording and views.
        // Swift 5 mode: the AuthenticationServices and LocalAuthentication classes are not Sendable.
        .target(name: "RightKitVaultProvider", dependencies: ["RightKitCredentials", "RightKitEngineClient"], swiftSettings: [.swiftLanguageMode(.v5)]),
        // The Swift side of crate rightkit-vault-provider-ffi. A host links that crate's static library; without it these
        // symbols are unresolved, so this is a product of its own and no test target depends on it.
        .target(name: "CRightKitVaultProviderFFI"),
        .target(name: "RightKitVaultProviderFFI", dependencies: ["CRightKitVaultProviderFFI", "RightKitVaultProvider"], swiftSettings: [.swiftLanguageMode(.v5)]),
        // The Swift side of crate rightkit-mesh-ffi (a phone's side of the device mesh). A host links that crate's static
        // library, so this is a product of its own and no test target depends on it.
        .target(name: "CRightKitMeshFFI"),
        // Only for this package's tests: the app supplies the real symbols.
        .target(name: "CRightKitMeshFFITestStub", dependencies: ["CRightKitMeshFFI"]),
        .target(name: "RightKitMeshLink", dependencies: ["CRightKitMeshFFI", "RightKitCredentials", "RightKitRemoteDesktopViewer"], linkerSettings: [.linkedFramework("SystemConfiguration"), .linkedFramework("Security")]),
        // RightKitAgentClient's link transport over the mesh. Links the mesh static library too, so its own product.
        .target(name: "RightKitAgentMeshLink", dependencies: ["RightKitAgentClient", "RightKitMeshLink"]),
        .testTarget(name: "RightKitVaultProviderTests", dependencies: ["RightKitVaultProvider"], swiftSettings: [.swiftLanguageMode(.v5)]),
        .testTarget(name: "RightKitAppleCredentialsTests", dependencies: ["RightKitAppleCredentials"]),
        .target(name: "RightKitOverlay"),
        .target(name: "RightKitActionChannel", linkerSettings: [.linkedFramework("Security", .when(platforms: [.macOS]))]),
        .testTarget(name: "RightKitActionChannelTests", dependencies: ["RightKitActionChannel"]),
        .target(name: "RightKitMenuBarHelper", dependencies: ["RightKitActionChannel"]),
        // C callback table and host-named export macro for a pill hosted from another language.
        .target(name: "RightKitPillCABI"),
        .target(name: "RightKitDictationPill", dependencies: ["RightKitOverlay", "RightKitPillCABI"]),
        .testTarget(name: "RightKitDictationPillTests", dependencies: ["RightKitDictationPill", "RightKitPillCABI"]),
        .target(name: "RightKitVoiceCommand", dependencies: ["RightKitStore"]),
        .target(name: "RightKitDictationCapture", dependencies: ["RightKitVoiceCommand", "RightKitStore", "RightKitAudio", "RightKitSpeech", "RightKitLiveActivity", "RightKitHotkeys"]),
        .target(name: "RightKitDictationLifecycle"),
        .testTarget(name: "RightKitDictationLifecycleTests", dependencies: ["RightKitDictationLifecycle"]),
        .target(name: "RightKitUIKitHost", dependencies: ["RightKitSpeech"], swiftSettings: [.swiftLanguageMode(.v5)]),
        .testTarget(name: "RightKitVoiceCommandTests", dependencies: ["RightKitVoiceCommand", "RightKitStore", "RightKitAudio"]),
        .testTarget(name: "RightKitDictationCaptureTests", dependencies: ["RightKitDictationCapture", "RightKitVoiceCommand", "RightKitStore", "RightKitAudio", "RightKitSpeech"]),
        .testTarget(name: "RightKitOverlayTests", dependencies: ["RightKitOverlay"]),
        // FSEvents file watcher (macOS only; the target is empty on iOS). CoreServices from the SDK.
        .target(name: "RightKitWatch"),
        .testTarget(name: "RightKitWatchTests", dependencies: ["RightKitWatch"]),
        .target(name: "RightKitUI"),
        .target(name: "RightKitDesign"),
        .testTarget(name: "RightKitUITests", dependencies: ["RightKitUI"]),
        // Pulse facade over the proposed rightkit-job-queue C ABI seam (design selection, not a qualified adoption).
        // Read-only reader for rightkit-db databases (Rust is the only writer); system SQLite3.
        .target(name: "RightKitDB", linkerSettings: [.linkedLibrary("sqlite3")]),
        .testTarget(name: "RightKitDBTests", dependencies: ["RightKitDB"]),
        // Content ingestion: extractors, job queue, library and model store (iOS; the portable parts also build on macOS).
        .target(name: "RightKitIngest", dependencies: ["RightKitFS", "RightKitPresentation", "RightKitSpeech"], swiftSettings: [.swiftLanguageMode(.v5)]),
        // Data root (Orthic Labs/<App>), escape-safe dataDir, atomic write, verified copy, append. Foundation/CryptoKit only.
        .target(name: "RightKitFS"),
        .testTarget(name: "RightKitFSTests", dependencies: ["RightKitFS"]),
        // Accessibility (AXUIElement reads/writes, window actions, AXObserver) and Carbon hot keys (macOS only; both targets are empty on iOS).
        .target(name: "RightKitAccessibility"),
        .testTarget(name: "RightKitAccessibilityTests", dependencies: ["RightKitAccessibility"]),
        .target(name: "RightKitHotkeys", dependencies: ["RightKitAccessibility"]),
        .testTarget(name: "RightKitHotkeysTests", dependencies: ["RightKitHotkeys"]),
        // Window placement commands, geometry and the zoom-button maximizer (macOS; the geometry is portable).
        .target(name: "RightKitWindowControl", dependencies: ["RightKitAccessibility", "RightKitEngineClient", "RightKitHotkeys", "RightKitOverlay", "RightKitSystem"], swiftSettings: [.swiftLanguageMode(.v5)]),
        .testTarget(name: "RightKitWindowControlTests", dependencies: ["RightKitWindowControl", "RightKitHotkeys"], swiftSettings: [.swiftLanguageMode(.v5)]),
        // Remote desktop host: one display as hardware H.264 and CGEvent input (macOS; only the rules are portable).
        .target(name: "RightKitRemoteDesktopHost", dependencies: [.target(name: "RightKitSystem", condition: .when(platforms: [.macOS]))]),
        .testTarget(name: "RightKitRemoteDesktopHostTests", dependencies: ["RightKitRemoteDesktopHost"]),
        // Typed-keyword text expansion through an event tap (macOS only; empty elsewhere).
        .target(name: "RightKitTextExpansion", dependencies: ["RightKitAccessibility", "RightKitHotkeys"], swiftSettings: [.swiftLanguageMode(.v5)]),
        .testTarget(name: "RightKitTextExpansionTests", dependencies: ["RightKitTextExpansion"], swiftSettings: [.swiftLanguageMode(.v5)]),
        // Path policy and file operations of a root move-to-Trash helper (macOS only; empty elsewhere).
        .target(name: "RightKitPrivilegedTrash"),
        .testTarget(name: "RightKitPrivilegedTrashTests", dependencies: ["RightKitPrivilegedTrash"]),
        // Finder Sync menu actions, extension-safe (macOS only; empty elsewhere).
        .target(name: "RightKitFinderMenu", swiftSettings: [.swiftLanguageMode(.v5)]),
        .testTarget(name: "RightKitFinderMenuTests", dependencies: ["RightKitFinderMenu"], swiftSettings: [.swiftLanguageMode(.v5)]),
        // Mounted disk image inspection, app install and eject (macOS only; empty elsewhere).
        .target(name: "RightKitDiskImage", swiftSettings: [.swiftLanguageMode(.v5)]),
        .testTarget(name: "RightKitDiskImageTests", dependencies: ["RightKitDiskImage"], swiftSettings: [.swiftLanguageMode(.v5)]),
        .target(name: "RightKitAudio"),
        .testTarget(name: "RightKitAudioTests", dependencies: ["RightKitAudio"]),
        .target(name: "RightKitTTS", dependencies: ["RightKitAudio"]),
        .testTarget(name: "RightKitTTSTests", dependencies: ["RightKitTTS", "RightKitAudio"]),
        .target(name: "RightKitHTTP"),
        .testTarget(name: "RightKitHTTPTests", dependencies: ["RightKitHTTP"]),
        .target(name: "RightKitLLM", dependencies: ["RightKitHTTP", "RightKitCredentials"]),
        .testTarget(name: "RightKitLLMTests", dependencies: ["RightKitLLM", "RightKitCredentials", "RightKitHTTP"]),
        .target(name: "RightKitUpdate", dependencies: ["RightKitHTTP", "RightKitPresentation"]),
        .testTarget(name: "RightKitUpdateTests", dependencies: ["RightKitUpdate", "RightKitHTTP"]),
        .target(name: "RightKitOAuth", dependencies: ["RightKitHTTP", "RightKitCredentials"]),
        .testTarget(name: "RightKitOAuthTests", dependencies: ["RightKitOAuth", "RightKitHTTP", "RightKitCredentials"]),
        .target(name: "RightKitAccount", dependencies: ["RightKitHTTP", "RightKitCredentials", "RightKitLicense"]),
        .testTarget(name: "RightKitAccountTests", dependencies: ["RightKitAccount", "RightKitHTTP", "RightKitCredentials", "RightKitLicense"]),
        .target(name: "RightKitHelperProtocol"),
        .testTarget(name: "RightKitHelperProtocolTests", dependencies: ["RightKitHelperProtocol"]),
        .target(name: "RightKitNotifications"),
        // Latest-value HealthKit reads, inert until the host allows them (iOS, watchOS). Its own target so only its users link HealthKit.
        .target(name: "RightKitHealth"),
        .testTarget(name: "RightKitNotificationsTests", dependencies: ["RightKitNotifications"]),
        .target(name: "RightKitSystem"),
        .testTarget(name: "RightKitSystemTests", dependencies: ["RightKitSystem"]),
        .target(name: "CRightKitEngine"),
        .target(name: "RightKitEngineClient", dependencies: [.target(name: "RightKitSystem", condition: .when(platforms: [.macOS]))]),
        .target(name: "RightKitEngine", dependencies: ["CRightKitEngine", "RightKitEngineClient"]),
        .target(name: "RightKitHub", dependencies: ["RightKitEngineClient"]),
        // Swift 5 mode: the monitors hand transcript readers and store caches to their own read queues.
        .target(name: "RightKitAgentSessions", dependencies: ["RightKitSystem", "RightKitWatch", "RightKitDB"], swiftSettings: [.swiftLanguageMode(.v5)]),
        .testTarget(name: "RightKitAgentSessionsTests", dependencies: ["RightKitAgentSessions"], swiftSettings: [.swiftLanguageMode(.v5)]),
        .target(name: "RightKitLauncher", dependencies: ["RightKitAccessibility", "RightKitEngineClient", "RightKitHotkeys", "RightKitOverlay", "RightKitPresentation", "RightKitSystem"]),
        .testTarget(name: "RightKitLauncherTests", dependencies: ["RightKitLauncher", "RightKitEngineClient", "RightKitSystem", "RightKitHotkeys"]),
        .testTarget(name: "RightKitSettingsModelTests", dependencies: ["RightKitSettingsModel", "RightKitEngineClient", "RightKitHub", "RightKitPresentation"]),
        // The Mac clipboard history on disk: sealed files, their JSON form and retention (macOS only; empty elsewhere).
        .target(name: "RightKitClipboardStore", dependencies: ["RightKitAppleCredentials", "RightKitLauncher", "RightKitPresentation"], swiftSettings: [.swiftLanguageMode(.v5)]),
        .testTarget(name: "RightKitClipboardStoreTests", dependencies: ["RightKitClipboardStore", "RightKitAppleCredentials"]),
        // Zstandard's single-file decoder (BSD-3-Clause; provenance in its README), for Claude Desktop's cache.
        .target(name: "CRightKitZstd", exclude: ["LICENSE", "README.md"]),
        // AI subscription usage readings: the sources, their credentials, response parsing and the account book. Swift twin of rightkit-ai-accounts, so readings work with the engine off.
        .target(name: "RightKitAIUsage", dependencies: ["CRightKitZstd", "RightKitAgentSessions", "RightKitAppleCredentials", "RightKitCredentials", "RightKitHTTP", "RightKitSystem", .target(name: "RightKitApprovals", condition: .when(platforms: [.macOS]))], swiftSettings: [.swiftLanguageMode(.v5)]),
        .testTarget(name: "RightKitAIUsageTests", dependencies: ["RightKitAIUsage", "RightKitAgentSessions", "RightKitSystem", .target(name: "RightKitApprovals", condition: .when(platforms: [.macOS]))]),
        .target(name: "RightKitHubQA", dependencies: ["RightKitHub"]),
        .testTarget(name: "RightKitEngineClientTests", dependencies: ["RightKitEngineClient", .target(name: "RightKitSystem", condition: .when(platforms: [.macOS]))]),
        .testTarget(name: "RightKitHubTests", dependencies: ["RightKitHub", "RightKitHubQA", "RightKitEngineClient"]),
        // Line-JSON `rightkit-sync-helper/1` CloudKit helper over RightKitCloudSync (macOS only; empty elsewhere).
        .executableTarget(name: "rightkit-cloudkit-helper", dependencies: ["RightKitCloudSync"]),
        .testTarget(name: "RightKitCloudKitHelperTests", dependencies: ["rightkit-cloudkit-helper", "RightKitCloudSync"]),
        // Bonjour discovery and certificate-pinned TLS for peer-to-peer send (rightkit#762).
        .target(name: "RightKitSend", dependencies: ["RightKitEngineClient"]),
        .testTarget(name: "RightKitSendTests", dependencies: ["RightKitSend"]),
        // Durable FIFO job queue on one atomically written file (rightkit#762).
        .target(name: "RightKitJobQueue"),
        .testTarget(name: "RightKitJobQueueTests", dependencies: ["RightKitJobQueue"]),
        // Line-JSON framing and request/response envelope for the CLI helper protocol (rightkit#762).
        .target(name: "RightKitCLIProtocol"),
        // Outbound URL policy against server-side request forgery (rightkit#762).
        .target(name: "RightKitURLPolicy"),
        .testTarget(name: "RightKitURLPolicyTests", dependencies: ["RightKitURLPolicy"]),
        // MDM-managed connection presets: strict parsing, HTTPS-only validation and the managed-configuration observer.
        .target(name: "RightKitManagedConfig"),
        // Platform hosts for engine tools; today the on-demand resource pack manager (iOS).
        .target(name: "RightKitToolHosts"),
        .testTarget(name: "RightKitToolHostsTests", dependencies: ["RightKitToolHosts"]),
        // Cloudflare and Fly.io account connectors.
        .target(name: "RightKitCloudProviders", dependencies: ["RightKitCredentials", "RightKitOAuth"]),
        // GitHub account, device-code sign-in and pull request client.
        .target(name: "RightKitGitHub", dependencies: ["RightKitCredentials", "RightKitOAuth"]),
        .testTarget(name: "RightKitGitHubTests", dependencies: ["RightKitGitHub"]),
        // On-device agent services over a host-supplied engine; the runtime client, session journal, deferred inbox, team fleet and git service.
        .target(name: "RightKitAgentMobile", dependencies: ["RightKitAgentClient", "RightKitAppleCredentials", "RightKitCloudProviders", "RightKitCredentials", "RightKitDiagnostics", "RightKitFS", "RightKitGitHub", "RightKitIntents", "RightKitLLM", "RightKitLiveActivity", "RightKitNotifications", "RightKitStore", "RightKitTranscriptContent", .target(name: "RightKitSpeech", condition: .when(platforms: [.iOS]))]),
        .testTarget(name: "RightKitAgentMobileTests", dependencies: ["RightKitAgentClient", "RightKitAgentMobile", "RightKitCloudProviders", "RightKitCredentials", "RightKitDiagnostics", "RightKitFS", "RightKitGitHub", "RightKitLLM", "RightKitNotifications", "RightKitStore", .target(name: "RightKitSpeech", condition: .when(platforms: [.iOS]))]),
        // Client halves of rightkit-daemon: cross-process wake and Darwin notify observer (rightkit#404), SSE parser
        // and Last-Event-ID replay stream (rightkit#1120). Foundation/Darwin only.
        .target(name: "CRightKitDarwinNotify"),
        .target(name: "RightKitDaemonClient", dependencies: ["CRightKitDarwinNotify"]),
        .target(name: "RightKitAgentClient", dependencies: ["RightKitApprovals", "RightKitCloudSync", "RightKitDaemonClient", "RightKitJobQueue", "RightKitLiveActivity", "RightKitStore"]),
        .testTarget(name: "RightKitAgentClientTests", dependencies: ["RightKitAgentClient", "RightKitCloudSync", "RightKitJobQueue", "RightKitLiveActivity", "RightKitStore"]),
        // Transcript export to Markdown and JSON, session package import, terminal escape stripping and message
        // link normalizing. Foundation; the export menu is iOS only.
        // File browser data: listing, search, read, contained write and revision caches under a workspace root.
        // File Provider over one folder: identifiers, containment, listing and the extension base class (iOS).
        .target(name: "RightKitFileProvider"),
        .testTarget(name: "RightKitFileProviderTests", dependencies: ["RightKitFileProvider"]),
        .target(name: "RightKitFileBrowser"),
        .testTarget(name: "RightKitFileBrowserTests", dependencies: ["RightKitFileBrowser"]),
        // Approval binding, signed proof and decision body; the device key is a RightKitCredentials OwnerKey.
        .target(name: "RightKitApprovals", dependencies: [
            "RightKitCredentials",
            .target(name: "RightKitEngineClient", condition: .when(platforms: [.macOS])),
            .target(name: "RightKitSystem", condition: .when(platforms: [.macOS])),
        ]),
        .testTarget(name: "RightKitApprovalsTests", dependencies: ["RightKitApprovals", "RightKitCredentials"]),
        .target(name: "RightKitTranscriptContent"),
        .testTarget(name: "RightKitTranscriptContentTests", dependencies: ["RightKitTranscriptContent"]),
        // Display value model for response surfaces: bounded text segmentation, composition, compact excerpts. Foundation only.
        .target(name: "RightKitPresentation"),
        .target(name: "RightKitStorageClient", dependencies: ["RightKitEngineClient"], swiftSettings: [.swiftLanguageMode(.v5)]),
        .target(name: "RightKitMonitorClient", dependencies: ["RightKitHub", "RightKitEngineClient"]),
        .target(name: "RightKitMemoryClient", dependencies: ["RightKitEngineClient"]),
        .target(name: "RightKitInboxClient", dependencies: [
            "RightKitEngineClient", "RightKitPresentation",
            .target(name: "RightKitApprovals", condition: .when(platforms: [.macOS])),
            .target(name: "RightKitSystem", condition: .when(platforms: [.macOS])),
        ]),
        .target(name: "RightKitActivityClient", dependencies: ["RightKitEngineClient", "RightKitSystem"]),
        .target(name: "RightKitAppsClient", dependencies: ["RightKitEngineClient", "RightKitPresentation"]),
        .target(name: "RightKitSettingsModel", dependencies: ["RightKitHub", "RightKitEngineClient", "RightKitLLM", "RightKitPresentation", "RightKitSystem"]),
        // Remote desktop viewer: H.264 picture, touch and key input over a transport the session engine supplies (iOS; the rules also build on macOS).
        // iOS terminal screen (SwiftTerm, MIT) over a transport, and the SSH-over-mesh adapter.
        .target(name: "RightKitRemoteTerminal", dependencies: ["RightKitCredentials", "RightKitMeshLink", .product(name: "SwiftTerm", package: "SwiftTerm", condition: .when(platforms: [.iOS]))]),
        .testTarget(name: "RightKitRemoteTerminalTests", dependencies: ["RightKitRemoteTerminal", "CRightKitMeshFFITestStub"]),
        .target(name: "RightKitRemoteDesktopViewer"),
        .testTarget(name: "RightKitRemoteDesktopViewerTests", dependencies: ["RightKitRemoteDesktopViewer"]),
        .target(name: "RightKitMeshClient", dependencies: ["RightKitMeshLink", "RightKitApprovals", "RightKitPresentation"]),
        .testTarget(name: "RightKitMeshClientTests", dependencies: ["RightKitMeshClient", "RightKitApprovals", "CRightKitMeshFFITestStub"]),
        .testTarget(name: "RightKitAssistantClientTests", dependencies: ["RightKitAssistantClient", "RightKitPresentation", "CRightKitMeshFFITestStub"]),
        .testTarget(name: "RightKitDesignTests", dependencies: ["RightKitDesign"]),
        .target(name: "RightKitAssistantClient", dependencies: ["RightKitCredentials", "RightKitMeshClient", "RightKitNotifications", "RightKitPresentation"]),
        .target(name: "RightKitAgentLoop", dependencies: ["RightKitAssistantClient", "RightKitLLM", "RightKitMeshClient", "RightKitPresentation"]),
        .testTarget(name: "RightKitAgentLoopTests", dependencies: ["RightKitAgentLoop", "RightKitPresentation", "CRightKitMeshFFITestStub"]),
        .testTarget(name: "RightKitMonitorClientTests", dependencies: ["RightKitMonitorClient", "RightKitEngineClient", "RightKitHub"]),
        .testTarget(name: "RightKitAppsClientTests", dependencies: ["RightKitAppsClient"]),
        .testTarget(name: "RightKitInboxClientTests", dependencies: ["RightKitInboxClient", "RightKitEngineClient", "RightKitPresentation"]),
        .testTarget(name: "RightKitMemoryClientTests", dependencies: ["RightKitMemoryClient", "RightKitEngineClient"]),
        .testTarget(name: "RightKitStorageClientTests", dependencies: ["RightKitStorageClient", "RightKitEngineClient"]),
        .testTarget(name: "RightKitPresentationTests", dependencies: ["RightKitPresentation"]),
    ],
)
