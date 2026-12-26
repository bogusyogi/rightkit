// Fly.io account connector. The host names the preference prefix and the secret store.
#if os(iOS) || os(macOS)
import Foundation
import Observation
import RightKitCredentials

public struct LocalRuntimeFlyioConfiguration: Encodable, Sendable {
    public let apiToken: String
    public let orgSlug: String
}

public struct FlyioApp: Decodable, Sendable, Equatable, Identifiable {
    public var id: String { name }
    public let name: String
    public let status: String?
}

public struct FlyioMachine: Decodable, Sendable, Equatable, Identifiable {
    public let id: String
    public let name: String?
    public let state: String?
    public let region: String?
}

public struct FlyioVolume: Decodable, Sendable, Equatable, Identifiable {
    public let id: String
    public let name: String?
    public let region: String?
    public let sizeGb: Int?

    enum CodingKeys: String, CodingKey {
        case id, name, region
        case sizeGb = "size_gb"
    }
}

public struct FlyioVolumePolicy: Sendable, Equatable {
    public enum Mode: String, Sendable, CaseIterable {
        case reuseExisting
        case createNew
    }

    public var mode: Mode = .reuseExisting
    public var existingVolumeID: String?
    public var newVolumeSizeGB: Int = 1

    public init(mode: Mode = .reuseExisting, existingVolumeID: String? = nil, newVolumeSizeGB: Int = 1) {
        self.mode = mode
        self.existingVolumeID = existingVolumeID
        self.newVolumeSizeGB = newVolumeSizeGB
    }
}

@MainActor
@Observable
public final class LocalFlyioConnector {
    private var connectedKey: String { defaultsPrefix + "connected" }
    private var orgSlugKey: String { defaultsPrefix + "org-slug" }
    private var appNameKey: String { defaultsPrefix + "app-name" }
    private var regionKey: String { defaultsPrefix + "region" }
    private var sizeKey: String { defaultsPrefix + "size" }
    private static let tokenSecretId = "flyio.com.api-token"

    public private(set) var isConnected: Bool
    public private(set) var orgSlug: String?
    public var selectedAppName: String?
    public var selectedRegion: String?
    public var selectedSize: String = "shared-cpu-1x"
    public var volumePolicy = FlyioVolumePolicy()

    public private(set) var apps: [FlyioApp] = []
    public private(set) var machines: [FlyioMachine] = []
    public private(set) var volumes: [FlyioVolume] = []
    public private(set) var isLoading = false
    public private(set) var lastError: String?

    private let defaultsPrefix: String
    private let defaults: UserDefaults
    private let secrets: SecretStore

    public init(defaultsPrefix: String, secrets: SecretStore, defaults: UserDefaults = .standard) {
        self.defaultsPrefix = defaultsPrefix
        self.defaults = defaults
        self.secrets = secrets
        isConnected = defaults.bool(forKey: defaultsPrefix + "connected")
        orgSlug = defaults.string(forKey: defaultsPrefix + "org-slug")
        selectedAppName = defaults.string(forKey: defaultsPrefix + "app-name")
        selectedRegion = defaults.string(forKey: defaultsPrefix + "region")
        selectedSize = defaults.string(forKey: defaultsPrefix + "size") ?? "shared-cpu-1x"
    }

    public func connect(apiToken: String, orgSlug: String) async throws {
        let trimmedToken = apiToken.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedOrg = orgSlug.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedToken.isEmpty else {
            throw FlyioFailure("Enter your Fly.io API token.")
        }
        guard !trimmedOrg.isEmpty else {
            throw FlyioFailure("Enter your Fly.io org slug (e.g. \"personal\").")
        }
        _ = try await listApps(apiToken: trimmedToken, orgSlug: trimmedOrg)
        try secrets.store(trimmedToken, kind: .toolAPIKey, id: Self.tokenSecretId)
        self.orgSlug = trimmedOrg
        isConnected = true
        lastError = nil
        defaults.set(true, forKey: connectedKey)
        defaults.set(trimmedOrg, forKey: orgSlugKey)
    }

    /// Connects, runs `connected` (clear the typed token there), then lists the apps.
    public func connect(
        apiToken: String, orgSlug: String, gate: AppLockGate, connected: @MainActor () -> Void
    ) async throws {
        try await connect(apiToken: apiToken, orgSlug: orgSlug)
        connected()
        await loadApps(gate: gate)
    }

    /// Apps first, then the selected app's machines; nothing when signed out.
    public func reloadIfConnected(gate: AppLockGate) async {
        guard isConnected else { return }
        await loadApps(gate: gate)
        await loadMachineState(gate: gate)
    }

    /// Stays connected, with ``lastError`` set, when the token could not be deleted.
    public func disconnect() {
        do {
            try secrets.remove(kind: .toolAPIKey, id: Self.tokenSecretId)
        } catch {
            lastError = (error as? LocalizedError)?.errorDescription ?? error.localizedDescription
            return
        }
        lastError = nil
        isConnected = false
        orgSlug = nil
        selectedAppName = nil
        selectedRegion = nil
        apps = []
        machines = []
        volumes = []
        defaults.removeObject(forKey: connectedKey)
        defaults.removeObject(forKey: orgSlugKey)
        defaults.removeObject(forKey: appNameKey)
        defaults.removeObject(forKey: regionKey)
    }

    public func configuration(gate: AppLockGate) async throws -> LocalRuntimeFlyioConfiguration {
        try await gate.unlockIfNeeded(reason: "Use Fly.io to run this workspace.")
        guard let token = try secrets.read(kind: .toolAPIKey, id: Self.tokenSecretId) else {
            throw FlyioFailure("Fly.io token is missing. Connect Fly.io again.")
        }
        guard let orgSlug, !orgSlug.isEmpty else {
            throw FlyioFailure("Fly.io org is missing. Connect Fly.io again.")
        }
        return .init(apiToken: token, orgSlug: orgSlug)
    }

    public func selectApp(_ name: String) {
        selectedAppName = name
        defaults.set(name, forKey: appNameKey)
    }

    public func selectRegion(_ region: String) {
        selectedRegion = region
        defaults.set(region, forKey: regionKey)
    }

    public func selectSize(_ size: String) {
        selectedSize = size
        defaults.set(size, forKey: sizeKey)
    }

    public func loadApps(gate: AppLockGate) async {
        isLoading = true
        defer { isLoading = false }
        do {
            let config = try await configuration(gate: gate)
            apps = try await listApps(apiToken: config.apiToken, orgSlug: config.orgSlug)
            lastError = nil
        } catch {
            lastError = (error as? LocalizedError)?.errorDescription ?? error.localizedDescription
        }
    }

    public func loadMachineState(gate: AppLockGate) async {
        guard let appName = selectedAppName, !appName.isEmpty else { return }
        isLoading = true
        defer { isLoading = false }
        do {
            let config = try await configuration(gate: gate)
            async let fetchedMachines: [FlyioMachine] = request(
                path: "apps/\(appName)/machines", token: config.apiToken
            )
            async let fetchedVolumes: [FlyioVolume] = request(
                path: "apps/\(appName)/volumes", token: config.apiToken
            )
            (machines, volumes) = try await (fetchedMachines, fetchedVolumes)
            lastError = nil
        } catch {
            lastError = (error as? LocalizedError)?.errorDescription ?? error.localizedDescription
        }
    }

    private func listApps(apiToken: String, orgSlug: String) async throws -> [FlyioApp] {
        let envelope: FlyioAppsEnvelope = try await request(
            path: "apps?org_slug=\(orgSlug)", token: apiToken
        )
        return envelope.apps
    }

    private func request<T: Decodable>(path: String, token: String) async throws -> T {
        guard let url = URL(string: "https://api.machines.dev/v1/\(path)") else {
            throw FlyioFailure("Invalid Fly.io request.")
        }
        var urlRequest = URLRequest(url: url)
        urlRequest.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        urlRequest.setValue("application/json", forHTTPHeaderField: "Accept")
        urlRequest.timeoutInterval = 15

        let session = URLSession(
            configuration: .ephemeral,
            delegate: FlyioNoRedirectSessionDelegate.shared,
            delegateQueue: nil
        )
        let (data, response) = try await session.data(for: urlRequest)
        let body = Data(data.prefix(512 * 1024))

        guard let http = response as? HTTPURLResponse else {
            throw FlyioFailure("Fly.io returned an invalid response.")
        }
        guard (200..<300).contains(http.statusCode) else {
            if let message = Self.errorMessage(from: body) {
                throw FlyioFailure(message)
            }
            throw FlyioFailure("Fly.io returned HTTP \(http.statusCode).")
        }
        return try JSONDecoder().decode(T.self, from: body)
    }

    private static func errorMessage(from body: Data) -> String? {
        guard let decoded = try? JSONDecoder().decode(FlyioErrorEnvelope.self, from: body) else {
            return nil
        }
        return decoded.error
    }
}

private final class FlyioNoRedirectSessionDelegate: NSObject, URLSessionTaskDelegate {
    static let shared = FlyioNoRedirectSessionDelegate()

    func urlSession(
        _ session: URLSession,
        task: URLSessionTask,
        willPerformHTTPRedirection response: HTTPURLResponse,
        newRequest request: URLRequest
    ) async -> URLRequest? {
        nil
    }
}

private struct FlyioErrorEnvelope: Decodable {
    let error: String?
}

private struct FlyioAppsEnvelope: Decodable {
    let apps: [FlyioApp]
}

public struct FlyioFailure: LocalizedError {
    let message: String
    public init(_ message: String) { self.message = message }
    public var errorDescription: String? { message }
}
extension FlyioVolume {
    public func label(unknownSize: String) -> String {
        "\(name ?? id) — \(sizeGb.map { "\($0) GiB" } ?? unknownSize)"
    }
}

extension FlyioMachine {
    public var displayName: String { name ?? id }

    public func status(unknownState: String, unsetRegion: String) -> String {
        "\(state ?? unknownState) · \(region ?? unsetRegion)"
    }
}

extension LocalFlyioConnector {
    /// Keeps the picked app, then reloads machine state; picking nothing only reloads.
    public func chooseApp(_ name: String?, gate: AppLockGate) {
        if let name { selectApp(name) }
        Task { await loadMachineState(gate: gate) }
    }
}

/// The sign-in form: what may be sent, and what a failure leaves on screen.
@MainActor
@Observable
public final class FlyioConnectModel {
    public var apiToken = ""
    public var orgSlug = ""
    public private(set) var isConnecting = false
    public private(set) var errorMessage: String?

    public init() {}

    public var canConnect: Bool { !isConnecting && !apiToken.isEmpty && !orgSlug.isEmpty }

    /// This form's error before the account's.
    public func notice(_ flyio: LocalFlyioConnector) -> String? { errorMessage ?? flyio.lastError }

    public func connect(_ flyio: LocalFlyioConnector, gate: AppLockGate) async {
        isConnecting = true
        defer { isConnecting = false }
        do {
            try await flyio.connect(apiToken: apiToken, orgSlug: orgSlug, gate: gate) {
                apiToken = ""
                errorMessage = nil
            }
        } catch {
            errorMessage = error.localizedDescription
        }
    }
}
#endif
