#if !os(watchOS)
import Foundation
import Observation

/// One provider's connection test. Only an API-key account can be tested, one test at a time.
@MainActor
@Observable
public final class ProviderConnectionTest {
    public private(set) var isChecking = false
    public private(set) var status: String?
    public private(set) var failed = false

    public init() {}

    public func canRun(for account: ProviderAccount) -> Bool {
        !isChecking && account.authMode == .apiKey
    }

    /// Forgets the last result, for when the account changes.
    public func clear() {
        status = nil
    }

    public func run(
        for account: ProviderAccount,
        connected: (_ models: Int) -> String,
        models: @MainActor () async throws -> [String]
    ) async {
        guard account.authMode == .apiKey else { return }
        isChecking = true
        status = nil
        defer { isChecking = false }
        do {
            let found = try await models()
            status = connected(found.count)
            failed = false
        } catch {
            status = error.localizedDescription
            failed = true
        }
    }
}
#endif
