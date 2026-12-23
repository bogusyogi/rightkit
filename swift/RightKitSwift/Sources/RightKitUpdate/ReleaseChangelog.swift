import Foundation

public struct ChangelogEntry: Identifiable, Codable, Equatable, Sendable {
    public let version: String
    public let date: String
    public let highlights: [String]

    public var id: String { version }

    public init(version: String, date: String, highlights: [String]) {
        self.version = version
        self.date = date
        self.highlights = highlights
    }
}

/// A newest-first release changelog for apps updated by their store: fetch, validate, cache and compare.
public struct ReleaseChangelog: Sendable {
    public typealias Send = @Sendable (URLRequest) async throws -> (Data, URLResponse)

    public enum Failure: Error, Equatable {
        case badResponse
        case invalidDocument
    }

    private struct Document: Decodable {
        let entries: [ChangelogEntry]
    }

    public let url: URL
    public let cacheKey: String
    public let defaultsSuiteName: String?

    public init(url: URL, cacheKey: String, defaultsSuiteName: String? = nil) {
        self.url = url
        self.cacheKey = cacheKey
        self.defaultsSuiteName = defaultsSuiteName
    }

    private var defaults: UserDefaults {
        defaultsSuiteName.flatMap { UserDefaults(suiteName: $0) } ?? .standard
    }

    public func fetch(send: Send) async throws -> [ChangelogEntry] {
        var request = URLRequest(url: url)
        request.httpMethod = "GET"
        request.timeoutInterval = 10
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        let (data, response) = try await send(request)
        guard let http = response as? HTTPURLResponse, (200..<300).contains(http.statusCode) else {
            throw Failure.badResponse
        }
        let document = try JSONDecoder().decode(Document.self, from: data)
        guard !document.entries.isEmpty,
              document.entries.allSatisfy({
                  $0.version.range(of: #"^[0-9]+(\.[0-9]+){0,3}$"#, options: .regularExpression) != nil
              })
        else { throw Failure.invalidDocument }
        return document.entries
    }

    /// Fetches and caches. A failed fetch keeps the earlier cache.
    public func refresh(send: Send) async {
        guard let entries = try? await fetch(send: send),
              let data = try? JSONEncoder().encode(entries)
        else { return }
        defaults.set(data, forKey: cacheKey)
    }

    public var cached: [ChangelogEntry] {
        if let data = defaults.data(forKey: cacheKey),
           let entries = try? JSONDecoder().decode([ChangelogEntry].self, from: data),
           !entries.isEmpty {
            return entries
        }
        return []
    }

    /// The newest cached version, or the installed one before any fetch.
    public func latestVersion(or installed: @autoclosure () -> String) -> String {
        cached.first?.version ?? installed()
    }

    /// Orders dotted numeric versions of any length; a missing part counts as zero.
    public static func compareVersions(_ lhs: String, _ rhs: String) -> ComparisonResult {
        let lhsParts = lhs.split(separator: ".").compactMap { Int($0) }
        let rhsParts = rhs.split(separator: ".").compactMap { Int($0) }
        let count = max(lhsParts.count, rhsParts.count)
        for index in 0..<count {
            let lhsPart = index < lhsParts.count ? lhsParts[index] : 0
            let rhsPart = index < rhsParts.count ? rhsParts[index] : 0
            if lhsPart != rhsPart { return lhsPart < rhsPart ? .orderedAscending : .orderedDescending }
        }
        return .orderedSame
    }
}
