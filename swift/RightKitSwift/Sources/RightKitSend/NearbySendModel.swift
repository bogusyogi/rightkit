import Foundation
import Observation
import RightKitEngineClient

public struct NearbySendDevice: Decodable, Identifiable, Sendable, Equatable {
    public let fingerprint: String
    public let alias: String
    public var id: String { fingerprint }
}

public struct NearbySendTransfer: Decodable, Sendable, Equatable {
    public let id: String
    public let state: String
    public let error: String?
}

public struct NearbySendNotice: Decodable, Sendable, Equatable {
    public let id: UInt64
    public let text: String
}

public struct NearbySendState: Decodable, Sendable, Equatable {
    public let running: Bool
    public let error: String?
    public let devices: [NearbySendDevice]?
    public let transfers: [NearbySendTransfer]?
    public let sendRequests: [String: String]?
    public let notice: NearbySendNotice?
}

/// The words for the progress of a send. The host owns every sentence.
public struct NearbySendWording: Sendable {
    public let started: String
    public let sent: String
    public let cancelled: String
    /// Used when a failed transfer carries no reason of its own.
    public let failed: String
    public let sending: String

    public init(started: String, sent: String, cancelled: String, failed: String, sending: String) {
        self.started = started
        self.sent = sent
        self.cancelled = cancelled
        self.failed = failed
        self.sending = sending
    }
}

/// Whether something can be sent now, and if not, why.
public enum NearbySendAvailability: Sendable, Equatable {
    case checking
    case unreadable
    /// Sharing is off, with the engine's reason when it gave one.
    case off(String?)
    case noDevices
    case ready
}

@MainActor
@Observable
public final class NearbySendModel {
    private let engine: any EngineClient
    private let wording: NearbySendWording
    public private(set) var share: NearbySendState?
    public private(set) var checked = false
    public private(set) var busy = false
    public private(set) var error: String?
    public private(set) var files: [String] = []
    private var requestId: String?
    public var target = ""
    public var text = ""

    public init(engine: any EngineClient, wording: NearbySendWording) {
        self.engine = engine
        self.wording = wording
    }

    public var devices: [NearbySendDevice] { share?.devices ?? [] }

    public var availability: NearbySendAvailability {
        guard let share else { return checked ? .unreadable : .checking }
        if !share.running { return .off(EngineWire.text(share.error)) }
        return devices.isEmpty ? .noDevices : .ready
    }

    public var canSend: Bool { ready && !busy }

    public var ready: Bool {
        devices.contains { $0.fingerprint == target }
            && (!files.isEmpty || !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
    }

    public var sentLine: String? {
        guard let requestId else { return nil }
        return Self.line(for: requestId, in: share, wording: wording)
    }

    /// The progress of one request. The engine's notice names no request, so it is never used here.
    nonisolated static func line(
        for requestId: String, in share: NearbySendState?, wording: NearbySendWording
    ) -> String {
        let transferId = share?.sendRequests?[requestId]
        guard let sent = share?.transfers?.first(where: { $0.id == transferId }) else {
            return wording.started
        }
        switch sent.state {
        case "done": return wording.sent
        case "cancelled": return wording.cancelled
        case "failed": return EngineWire.text(sent.error) ?? wording.failed
        default: return wording.sending
        }
    }

    public func run() async {
        while !Task.isCancelled {
            await refresh()
            try? await Task.sleep(for: .seconds(3))
        }
    }

    public func add(_ paths: [String]) {
        for path in paths where !files.contains(path) { files.append(path) }
        requestId = nil
    }

    public func remove(_ path: String) {
        files.removeAll { $0 == path }
    }

    public func send() async {
        guard canSend else { return }
        busy = true
        defer { busy = false }
        error = nil
        requestId = nil
        let request = UUID().uuidString
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        var params: [String: Any] = ["to": target, "paths": files, "requestId": request]
        if !trimmed.isEmpty { params["text"] = trimmed }
        do {
            let body = try JSONSerialization.data(withJSONObject: params)
            _ = try await engine.call("share_send", params: body, timeout: .seconds(60))
            requestId = request
            text = ""
            files = []
            await refresh()
        } catch {
            self.error = EngineWire.describe(error)
        }
    }

    private func refresh() async {
        do {
            share = try await engine.call(
                "share_state", EngineEmpty(), as: NearbySendState.self, timeout: .seconds(10))
        } catch is CancellationError {
            return
        } catch {
            share = nil
        }
        checked = true
    }
}
