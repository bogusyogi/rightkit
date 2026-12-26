#if !os(watchOS)
import Foundation

public indirect enum LocalDeferredInboxJSONValue: Codable, Sendable {
    case null
    case bool(Bool)
    case number(Double)
    case string(String)
    case array([LocalDeferredInboxJSONValue])
    case object([String: LocalDeferredInboxJSONValue])

    public init(from decoder: Decoder) throws {
        let container = try decoder.singleValueContainer()
        if container.decodeNil() {
            self = .null
        } else if let value = try? container.decode(Bool.self) {
            self = .bool(value)
        } else if let value = try? container.decode(Double.self) {
            self = .number(value)
        } else if let value = try? container.decode(String.self) {
            self = .string(value)
        } else if let value = try? container.decode([LocalDeferredInboxJSONValue].self) {
            self = .array(value)
        } else {
            self = .object(try container.decode([String: LocalDeferredInboxJSONValue].self))
        }
    }

    public func encode(to encoder: Encoder) throws {
        var container = encoder.singleValueContainer()
        switch self {
        case .null: try container.encodeNil()
        case .bool(let value): try container.encode(value)
        case .number(let value): try container.encode(value)
        case .string(let value): try container.encode(value)
        case .array(let value): try container.encode(value)
        case .object(let value): try container.encode(value)
        }
    }
}

public struct LocalDeferredInboxMessage: Codable, Identifiable, Sendable {
    public let id: UInt64
    public let channel: String
    public let body: String
    public let data: LocalDeferredInboxJSONValue?
    public let enqueuedAtMs: UInt64
}

public struct LocalDeferredInboxSnapshot: Codable, Sendable {
    public let messages: [LocalDeferredInboxMessage]
    public let droppedTotal: UInt64
    public let pendingCount: Int

    public init(messages: [LocalDeferredInboxMessage], droppedTotal: UInt64, pendingCount: Int) {
        self.messages = messages
        self.droppedTotal = droppedTotal
        self.pendingCount = pendingCount
    }
}

public struct LocalDeferredInboxBridge: @unchecked Sendable {
    let raw: OpaquePointer
    let engine: LocalAgentEngine

    public enum Failure: Error, LocalizedError {
        case runtime(String)
        case decoding(String)

        public var errorDescription: String? {
            switch self {
            case .runtime(let message): return message
            case .decoding(let message): return "Inbox response could not be decoded: \(message)"
            }
        }
    }

    public func deferWork(id: String) throws {
        let status = id.withCString { engine.runtimeDeferInboxWork(raw, $0) }
        guard status == 0 else { throw Failure.runtime(lastError()) }
    }

    public func resolveWork(
        id: String,
        content: String,
        isError: Bool = false,
        dataJSON: String? = nil
    ) throws {
        let status = id.withCString { idPointer in
            content.withCString { contentPointer in
                dataJSON?.withCString { dataPointer in
                    engine.runtimeResolveInboxWork(
                        raw, idPointer, contentPointer, isError, dataPointer)
                } ?? engine.runtimeResolveInboxWork(
                    raw, idPointer, contentPointer, isError, nil)
            }
        }
        guard status == 0 else { throw Failure.runtime(lastError()) }
    }

    @discardableResult
    public func postLocalMessage(
        channel: String,
        body: String,
        dataJSON: String? = nil
    ) throws -> UInt64 {
        let id = channel.withCString { channelPointer in
            body.withCString { bodyPointer in
                dataJSON?.withCString { dataPointer in
                    engine.runtimePostLocalInboxMessage(
                        raw, channelPointer, bodyPointer, dataPointer)
                } ?? engine.runtimePostLocalInboxMessage(
                    raw, channelPointer, bodyPointer, nil)
            }
        }
        guard id >= 0 else { throw Failure.runtime(lastError()) }
        return UInt64(id)
    }

    public func read(limit: Int = 20) throws -> LocalDeferredInboxSnapshot {
        guard let pointer = engine.runtimeReadAsyncInbox(raw, Int32(limit)) else {
            throw Failure.runtime(lastError())
        }
        defer { engine.stringFree(pointer) }
        let data = Data(String(cString: pointer).utf8)
        do {
            return try JSONDecoder().decode(LocalDeferredInboxSnapshot.self, from: data)
        } catch {
            throw Failure.decoding(error.localizedDescription)
        }
    }

    @discardableResult
    public func acknowledge(through id: UInt64) throws -> Int {
        let count = engine.runtimeAcknowledgeAsyncInbox(raw, Int64(id))
        guard count >= 0 else { throw Failure.runtime(lastError()) }
        return Int(count)
    }

    private func lastError() -> String {
        guard let pointer = engine.runtimeLastError(raw) else {
            return "local runtime rejected inbox request"
        }
        defer { engine.stringFree(pointer) }
        return String(cString: pointer)
    }
}
#endif
