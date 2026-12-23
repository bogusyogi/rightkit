import Foundation

public struct MobileCapabilityStatus: Codable, Identifiable, Sendable {
    public let id: String
    public let name: String
    public let available: Bool
    public let reason: String
    public let toolName: String?

    /// The WasmKit sandbox is linked by the host, so its own answer replaces the catalog's.
    public func resolved(wasmRuntimeConfigured: Bool, wasmReadyReason: String) -> (available: Bool, reason: String) {
        guard id == MobileCapabilityStatus.wasmComputeID, wasmRuntimeConfigured else {
            return (id == MobileCapabilityStatus.wasmComputeID ? false : available, reason)
        }
        return (true, wasmReadyReason)
    }

    public static let wasmComputeID = "wasmCompute"
}

public struct MobileCapabilityReport: Codable, Sendable {
    public let capabilities: [MobileCapabilityStatus]
    public let resourcePacks: [String]
    public let toolNames: [String]
}

/// The reply of the engine's Wasm executor self test.
public enum WasmSelfTestReply: Equatable, Sendable {
    case invalid
    case passed
    case failed(String?)

    public init(_ reply: String) {
        guard let object = try? JSONSerialization.jsonObject(with: Data(reply.utf8)) as? [String: Any] else {
            self = .invalid
            return
        }
        self = object["ok"] as? Bool == true ? .passed : .failed(object["error"] as? String)
    }
}
