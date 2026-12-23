import Foundation

/// Currency and coin rates fetched over HTTPS, at most daily, and cached in one JSON file.
@MainActor
public final class RightKitCurrencyRateStore: RightKitCurrencyRates {
    public struct Snapshot: Codable, Sendable {
        public let date: Date
        public let coinDate: Date?
        public let perUSD: [String: Double]
        public let usdPerCoin: [String: Double]

        public init(date: Date, coinDate: Date?, perUSD: [String: Double], usdPerCoin: [String: Double]) {
            self.date = date
            self.coinDate = coinDate
            self.perUSD = perUSD
            self.usdPerCoin = usdPerCoin
        }

        public var coinsMissed: Bool { (coinDate ?? .distantPast) < date }
    }

    public struct Endpoints: Sendable {
        /// Answers `{"rates": {"USD": 1, ...}}` in units per US dollar.
        public var fiat: String
        /// Takes the comma-joined coin ids and answers `{"<id>": {"usd": price}}`.
        public var coins: @Sendable (_ ids: String) -> String
        /// Coin symbol to the id the coin endpoint knows it by.
        public var coinIDs: [String: String]

        public init(fiat: String, coins: @escaping @Sendable (_ ids: String) -> String, coinIDs: [String: String]) {
            self.fiat = fiat
            self.coins = coins
            self.coinIDs = coinIDs
        }
    }

    public typealias Recorder = @MainActor @Sendable (_ event: String, _ counts: [String: Int]) -> Void

    private static let maxAge: TimeInterval = 86_400
    private static let retryAfter: TimeInterval = 3_600

    private let cacheURL: URL
    private let endpoints: Endpoints
    private let record: Recorder
    public private(set) var snapshot: Snapshot?
    private var loaded = false
    private var fetching = false
    private var lastAttempt: Date?
    public var onUpdate: (() -> Void)?

    public init(cacheURL: URL, endpoints: Endpoints, record: @escaping Recorder) {
        self.cacheURL = cacheURL
        self.endpoints = endpoints
        self.record = record
    }

    public func preload() {
        guard !loaded else { return }
        let url = cacheURL
        DispatchQueue.global(qos: .utility).async { [weak self] in
            let saved = (try? Data(contentsOf: url)).flatMap { try? JSONDecoder().decode(Snapshot.self, from: $0) }
            DispatchQueue.main.async { [weak self] in
                MainActor.assumeIsolated {
                    guard let self, !self.loaded else { return }
                    self.loaded = true
                    if let saved { self.snapshot = saved }
                }
            }
        }
    }

    public var date: Date? {
        loadIfNeeded()
        return snapshot?.date
    }

    public var coinDate: Date? {
        loadIfNeeded()
        return snapshot?.coinDate ?? snapshot?.date
    }

    public func perUSD(_ code: String) -> Double? {
        loadIfNeeded()
        return snapshot?.perUSD[code]
    }

    public func isCoin(_ symbol: String) -> Bool { endpoints.coinIDs[symbol] != nil }

    public func usdPerCoin(_ symbol: String) -> Double? {
        loadIfNeeded()
        return snapshot?.usdPerCoin[symbol]
    }

    public func refreshIfStale() {
        loadIfNeeded()
        if fetching { return }
        if let snapshot, Date().timeIntervalSince(snapshot.date) < Self.maxAge, !snapshot.coinsMissed { return }
        if let lastAttempt, Date().timeIntervalSince(lastAttempt) < Self.retryAfter { return }
        fetching = true
        lastAttempt = Date()
        let previous = snapshot
        Task {
            let fresh = await self.fetch(previous: previous)
            self.fetching = false
            guard let fresh else { return }
            self.snapshot = fresh
            self.save(fresh)
            self.onUpdate?()
        }
    }

    private func fetch(previous: Snapshot?) async -> Snapshot? {
        guard let fiatData = await download(endpoints.fiat) else {
            record("launcher_rates.fiat_download_failed", [:])
            return nil
        }
        guard let object = try? JSONSerialization.jsonObject(with: fiatData) as? [String: Any],
              let rates = object["rates"] as? [String: Double], rates["USD"] != nil
        else {
            record("launcher_rates.fiat_format_changed", [:])
            return nil
        }
        let now = Date()
        var prices: [String: Double] = [:]
        var coinDate: Date?
        let ids = endpoints.coinIDs.values.sorted().joined(separator: ",")
        if let coinData = await download(endpoints.coins(ids)),
           let coins = try? JSONSerialization.jsonObject(with: coinData) as? [String: [String: Double]] {
            for (symbol, id) in endpoints.coinIDs {
                if let usd = coins[id]?["usd"] { prices[symbol] = usd }
            }
            coinDate = now
        } else {
            record("launcher_rates.coin_fetch_failed", [:])
            prices = previous?.usdPerCoin ?? [:]
            coinDate = previous?.coinDate ?? previous?.date
        }
        return Snapshot(date: now, coinDate: coinDate, perUSD: rates, usdPerCoin: prices)
    }

    private func download(_ address: String) async -> Data? {
        guard let url = URL(string: address), url.scheme == "https" else { return nil }
        var request = URLRequest(url: url)
        request.timeoutInterval = 10
        guard let result = try? await URLSession.shared.data(for: request) else {
            record("launcher_rates.request_failed", [:])
            return nil
        }
        let status = (result.1 as? HTTPURLResponse)?.statusCode ?? 0
        guard status == 200 else {
            record("launcher_rates.bad_status", ["status": status])
            return nil
        }
        return result.0
    }

    private func loadIfNeeded() {
        guard !loaded else { return }
        loaded = true
        guard let data = try? Data(contentsOf: cacheURL) else { return }
        snapshot = try? JSONDecoder().decode(Snapshot.self, from: data)
    }

    private func save(_ snapshot: Snapshot) {
        try? FileManager.default.createDirectory(at: cacheURL.deletingLastPathComponent(), withIntermediateDirectories: true)
        guard let data = try? JSONEncoder().encode(snapshot) else { return }
        do { try data.write(to: cacheURL, options: .atomic) } catch {
            record("launcher_rates.cache_write_failed", [:])
        }
    }
}
