import Combine
import Foundation
#if canImport(UIKit) && !os(watchOS)
import UIKit
#endif

public struct AppStoreUpdateMessages: Sendable {
    public var noBundleIdentifier = "This build has no App Store bundle identifier."
    public var unavailable = "App Store update check is unavailable."
    public var notListed = "This build is not listed on the App Store yet."
    public var available: @Sendable (String) -> String = { "Version \($0) is available." }
    public var upToDate = "You’re up to date."
    public var cancelled = "Update check cancelled."
    public var failed = "Couldn’t check for updates right now."

    public init() {}
}

/// Compares the installed version with the App Store listing for this bundle identifier.
@MainActor
public final class AppStoreUpdateController: ObservableObject {
    struct StoreListing: Decodable {
        let version: String
        let trackViewURL: URL?

        enum CodingKeys: String, CodingKey {
            case version
            case trackViewURL = "trackViewUrl"
        }
    }

    @Published public private(set) var isChecking = false
    @Published public private(set) var availableVersion: String?
    @Published public private(set) var storeURL: URL?
    @Published public var message = ""

    private let messages: AppStoreUpdateMessages
    private let urlSession: URLSession
    private let bundle: Bundle

    public init(
        messages: AppStoreUpdateMessages = AppStoreUpdateMessages(),
        urlSession: URLSession = .shared,
        bundle: Bundle = .main
    ) {
        self.messages = messages
        self.urlSession = urlSession
        self.bundle = bundle
    }

    public var currentVersion: String {
        (bundle.infoDictionary?["CFBundleShortVersionString"] as? String)
            ?? (bundle.infoDictionary?["CFBundleVersion"] as? String)
            ?? "0.0.0"
    }

    public var updateAvailable: Bool {
        guard let availableVersion else { return false }
        return Self.compare(availableVersion, currentVersion) == .orderedDescending
    }

    public func check() async {
        guard !isChecking else { return }
        isChecking = true
        message = ""
        defer { isChecking = false }

        guard let bundleID = bundle.bundleIdentifier,
              var components = URLComponents(string: "https://itunes.apple.com/lookup") else {
            message = messages.noBundleIdentifier
            return
        }
        components.queryItems = [URLQueryItem(name: "bundleId", value: bundleID)]
        guard let url = components.url else {
            message = messages.unavailable
            return
        }

        do {
            var request = URLRequest(url: url)
            request.timeoutInterval = 10
            request.setValue("application/json", forHTTPHeaderField: "Accept")
            let (data, response) = try await urlSession.data(for: request)
            guard let http = response as? HTTPURLResponse, (200..<300).contains(http.statusCode) else {
                throw UpdateError.badResponse
            }
            let payload = try JSONDecoder().decode(LookupResponse.self, from: data)
            guard let listing = payload.results.first else {
                message = messages.notListed
                availableVersion = nil
                storeURL = nil
                return
            }
            availableVersion = listing.version
            storeURL = listing.trackViewURL
            message = updateAvailable ? messages.available(listing.version) : messages.upToDate
        } catch is CancellationError {
            message = messages.cancelled
        } catch {
            message = messages.failed
        }
    }

    public func openStore() {
        #if canImport(UIKit) && !os(watchOS)
        guard let storeURL else { return }
        UIApplication.shared.open(storeURL)
        #endif
    }

    private struct LookupResponse: Decodable {
        let results: [StoreListing]
    }

    private enum UpdateError: Error {
        case badResponse
    }

    public nonisolated static func compare(_ lhs: String, _ rhs: String) -> ComparisonResult {
        let left = lhs.split(separator: ".").map { Int($0) ?? 0 }
        let right = rhs.split(separator: ".").map { Int($0) ?? 0 }
        for index in 0..<max(left.count, right.count) {
            let l = index < left.count ? left[index] : 0
            let r = index < right.count ? right[index] : 0
            if l != r { return l < r ? .orderedAscending : .orderedDescending }
        }
        return .orderedSame
    }
}
