#if !os(watchOS)
import Foundation

/// The capability catalog and probe calls of a host's mobile engine C ABI. Each call takes a JSON
/// request and returns a string the host's `free` releases.
public struct MobileCapabilityClient: Sendable {
    public typealias Call = @Sendable (UnsafePointer<CChar>) -> UnsafeMutablePointer<CChar>?
    public typealias Free = @Sendable (UnsafeMutablePointer<CChar>) -> Void

    public struct Labels: Sendable {
        public let malformed: String
        public let catalogUnavailable: String
        public let probeFailed: String
        public let probeEmpty: String

        public init(malformed: String, catalogUnavailable: String, probeFailed: String, probeEmpty: String) {
            self.malformed = malformed
            self.catalogUnavailable = catalogUnavailable
            self.probeFailed = probeFailed
            self.probeEmpty = probeEmpty
        }
    }

    public struct Failure: LocalizedError {
        private let message: String
        public var errorDescription: String? { message }
        init(_ message: String) { self.message = message }
    }

    private struct Envelope<Value: Decodable>: Decodable {
        let ok: Bool
        let value: Value?
        let error: String?
    }

    private struct CatalogRequest: Encodable {
        let fetchedResourcePacks: [String]
        let onDeviceInferenceAvailable: Bool
        let wasmComputeAvailable: Bool
    }

    private let catalogCall: Call
    private let probeCall: Call
    private let free: Free
    private let labels: Labels

    /// Copies the executor's self-test reply and releases the host's string; nil when there is none.
    public func selfTestReply(_ selfTest: () -> UnsafeMutablePointer<CChar>?) -> String? {
        guard let pointer = selfTest() else { return nil }
        defer { free(pointer) }
        return String(cString: pointer)
    }

    public init(catalog: @escaping Call, probe: @escaping Call, free: @escaping Free, labels: Labels) {
        self.catalogCall = catalog
        self.probeCall = probe
        self.free = free
        self.labels = labels
    }

    public func catalog<Report: Decodable>(
        resourcePacks: [String], onDeviceInferenceAvailable: Bool = false, wasmComputeAvailable: Bool
    ) async throws -> Report {
        let envelope: Envelope<Report> = try await dispatch(
            CatalogRequest(
                fetchedResourcePacks: resourcePacks,
                onDeviceInferenceAvailable: onDeviceInferenceAvailable,
                wasmComputeAvailable: wasmComputeAvailable
            ), through: catalogCall)
        guard envelope.ok, let value = envelope.value else {
            throw Failure(envelope.error ?? labels.catalogUnavailable)
        }
        return value
    }

    public func probe(capability: String, sessionId: String, workspaceRoot: String) async throws -> String {
        struct Request: Encodable {
            let capability: String
            let sessionId: String
            let workspaceRoot: String
        }
        let envelope: Envelope<String> = try await dispatch(
            Request(capability: capability, sessionId: sessionId, workspaceRoot: workspaceRoot),
            through: probeCall)
        guard envelope.ok else {
            throw Failure(envelope.error ?? labels.probeFailed)
        }
        return envelope.value ?? labels.probeEmpty
    }

    private func dispatch<Request: Encodable, Value: Decodable>(
        _ request: Request, through call: @escaping Call
    ) async throws -> Envelope<Value> {
        let payload = try JSONEncoder().encode(request)
        let free = self.free
        let raw: String? = await withCheckedContinuation { continuation in
            DispatchQueue.global(qos: .userInitiated).async {
                let result = String(data: payload, encoding: .utf8)?.withCString { pointer -> String? in
                    guard let response = call(pointer) else { return nil }
                    defer { free(response) }
                    return String(cString: response)
                }
                continuation.resume(returning: result)
            }
        }
        guard let raw, let data = raw.data(using: .utf8) else {
            throw Failure(labels.malformed)
        }
        return try JSONDecoder().decode(Envelope<Value>.self, from: data)
    }
}
#endif
