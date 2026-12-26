#if !os(watchOS)
import Foundation
import Observation

/// Screen state for the mobile capability catalog, probes and the Wasm executor self test.
@MainActor
@Observable
public final class MobileCapabilityStatusModel {
    public struct Messages: Sendable {
        public let checking: String
        public let wasmNotConfigured: String
        public let wasmInvalid: String
        public let wasmPassed: String
        public let wasmFailed: String

        public init(
            checking: String, wasmNotConfigured: String, wasmInvalid: String, wasmPassed: String, wasmFailed: String
        ) {
            self.checking = checking
            self.wasmNotConfigured = wasmNotConfigured
            self.wasmInvalid = wasmInvalid
            self.wasmPassed = wasmPassed
            self.wasmFailed = wasmFailed
        }
    }

    public private(set) var report: MobileCapabilityReport?
    public private(set) var error: String?
    public private(set) var probeResult: String?

    private let messages: Messages

    public init(messages: Messages) {
        self.messages = messages
    }

    public var isChecking: Bool { probeResult == messages.checking }

    public func reload(_ fetch: @MainActor () async throws -> MobileCapabilityReport) async {
        do {
            report = try await fetch()
            error = nil
        } catch {
            report = nil
            self.error = error.localizedDescription
        }
    }

    /// Runs the capability's own check. A probe runs in the first of `workspaceRoots`, or in `fallbackRoot` when
    /// there is none; the self test runs only when a runtime is configured.
    public func check(
        _ capability: MobileCapabilityStatus,
        workspaceRoots: [String],
        fallbackRoot: String,
        wasmRuntimeConfigured: Bool,
        probe call: @MainActor (_ capability: String, _ workspaceRoot: String) async throws -> String,
        selfTest: () -> String?
    ) async {
        switch capability.check {
        case .selfTest: checkWasm { wasmRuntimeConfigured ? selfTest() : nil }
        case .probe: await probe { try await call(capability.id, workspaceRoots.first ?? fallbackRoot) }
        case nil: break
        }
    }

    public func probe(_ call: @MainActor () async throws -> String) async {
        probeResult = messages.checking
        do {
            probeResult = try await call()
        } catch {
            probeResult = error.localizedDescription
        }
    }

    /// - Parameter selfTest: the executor's raw reply; nil when no runtime is configured.
    public func checkWasm(_ selfTest: () -> String?) {
        probeResult = messages.checking
        guard let reply = selfTest() else {
            probeResult = messages.wasmNotConfigured
            return
        }
        switch WasmSelfTestReply(reply) {
        case .invalid: probeResult = messages.wasmInvalid
        case .passed: probeResult = messages.wasmPassed
        case .failed(let message): probeResult = message ?? messages.wasmFailed
        }
    }
}
#endif
