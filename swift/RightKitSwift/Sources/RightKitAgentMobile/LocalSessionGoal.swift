#if !os(watchOS)
import Foundation
import Observation

@MainActor
@Observable
public final class LocalSessionGoal {
    public private(set) var status: LocalGoalStatus?
    public private(set) var error: String?
    public private(set) var isAuditInFlight = false

    public init() {}

    public func reset() {
        status = nil
        error = nil
        isAuditInFlight = false
    }

    public func clearInFlight() {
        isAuditInFlight = false
    }

    public func load(from runtime: LocalRuntime) async throws {
        status = try await runtime.goalStatus()
    }

    public func create(_ goal: String, on runtime: LocalRuntime, afterSuccess: @MainActor () async -> Void) async {
        do {
            status = try await runtime.createGoal(goal)
            error = nil
            await afterSuccess()
        } catch {
            self.error = Self.describe(error)
        }
    }

    public func audit(on runtime: LocalRuntime, isCurrent: () -> Bool, afterSuccess: @MainActor () async -> Void) async {
        isAuditInFlight = true
        defer {
            if isCurrent() {
                isAuditInFlight = false
            }
        }
        do {
            let result = try await runtime.auditGoal()
            guard isCurrent() else { return }
            status = result
            error = nil
            await afterSuccess()
        } catch {
            guard isCurrent() else { return }
            self.error = Self.describe(error)
        }
    }

    public func stop(on runtime: LocalRuntime, afterSuccess: @MainActor () async -> Void) async {
        do {
            status = try await runtime.stopGoal()
            error = nil
            await afterSuccess()
        } catch {
            self.error = Self.describe(error)
        }
    }

    private static func describe(_ error: Error) -> String {
        (error as? LocalizedError)?.errorDescription ?? error.localizedDescription
    }
}
#endif
