import Foundation
import Observation
import RightKitEngineClient

public enum NeedsKind: String, Sendable, CaseIterable {
    case question
    case structuredInput = "structured-input"
    case artifactInput = "artifact-input"
    case privateInput = "private-input"
    case credentialSetup = "credential-setup"
    case connectAccount = "connect-account"
    case paymentMethodSetup = "payment-method-setup"
    case browserTakeover = "browser-takeover"
    case permissionGrant = "permission-grant"
    case effectApproval = "effect-approval"
    case manualAction = "manual-action"

    public var protected: Bool {
        self == .privateInput || self == .credentialSetup || self == .paymentMethodSetup || self == .browserTakeover
    }
}

public struct NeedsField: Identifiable, Sendable, Equatable {
    public let name: String
    public let label: String
    public let type: String
    public let required: Bool
    public let choices: [String]

    public var id: String { name }

    public var input: NeedsFieldInput {
        if !choices.isEmpty { return .choice }
        switch type {
        case "boolean": return .flag
        case "file": return .file
        case "number": return .number
        default: return .text
        }
    }
}

/// The control a field needs.
public enum NeedsFieldInput: Sendable {
    case choice
    case flag
    case file
    case number
    case text
}

public struct NeedsRequest: Identifiable, Sendable, Equatable {
    public let id: String
    public let revision: Int64
    public let kind: NeedsKind
    public let purpose: String
    public let fields: [NeedsField]
    public let expiresAt: Date?

    public var presentation: NeedsPresentation {
        kind.protected ? .protected : kind == .effectApproval ? .approval : .form
    }
}

/// How a request is answered: only on a trusted screen, by one of the four answers, or by a form.
public enum NeedsPresentation: Sendable {
    case protected
    case approval
    case form
}

public enum NeedsAnswer: String, CaseIterable, Sendable {
    case once
    case conversation = "this_conversation"
    case alwaysHere = "always_here"
    case deny
}

@MainActor
@Observable
public final class NeedsYouModel {
    private let engine: any EngineClient
    public private(set) var requests: [NeedsRequest] = []
    public private(set) var error: String?
    public private(set) var busy: Set<String> = []
    public private(set) var loaded = false
    public private(set) var stopped: Bool? = false
    public var values: [String: String] = [:]

    public init(engine: any EngineClient) {
        self.engine = engine
    }

    public func run() async {
        while !Task.isCancelled {
            await refresh()
            try? await Task.sleep(for: .seconds(4))
        }
    }

    public func refresh() async {
        do {
            let reply = try await EngineWire.call(engine, "needs.list")
            let rows = reply["requests"] as? [[String: Any]] ?? []
            requests = rows.compactMap(Self.parse)
            error = nil
        } catch is CancellationError {
            return
        } catch {
            self.error = EngineWire.describe(error)
        }
        let state = try? await EngineWire.call(engine, "agent.state")
        stopped = state?["stopped"] as? Bool
        loaded = true
    }

    public func resume() async {
        do {
            _ = try await EngineWire.call(engine, "agent.resume")
            await refresh()
        } catch is CancellationError {
            return
        } catch {
            self.error = EngineWire.describe(error)
        }
    }

    private static func parse(_ row: [String: Any]) -> NeedsRequest? {
        guard
            let id = EngineWire.text(row["request_id"]),
            let kindWord = EngineWire.text(row["kind"]),
            let kind = NeedsKind(rawValue: kindWord)
        else { return nil }
        let schema = row["schema"] as? [String: Any]
        let fields = (schema?["fields"] as? [[String: Any]] ?? []).compactMap { field -> NeedsField? in
            guard let name = EngineWire.text(field["name"]) else { return nil }
            return NeedsField(
                name: name,
                label: EngineWire.text(field["label"]) ?? name,
                type: EngineWire.text(field["field_type"]) ?? "text",
                required: field["required"] as? Bool ?? false,
                choices: field["choices"] as? [String] ?? []
            )
        }
        return NeedsRequest(
            id: id,
            revision: EngineWire.number(row["revision"]) ?? 0,
            kind: kind,
            purpose: row["purpose"] as? String ?? "",
            fields: fields,
            expiresAt: EngineWire.date(milliseconds: EngineWire.number(row["expires_at_ms"]))
        )
    }

    public func key(_ request: NeedsRequest, _ field: NeedsField) -> String { "\(request.id)/\(field.name)" }

    /// The typed value of a field, empty until something is typed.
    public subscript(request: NeedsRequest, field: NeedsField) -> String {
        get { values[key(request, field)] ?? "" }
        set { values[key(request, field)] = newValue }
    }

    /// The value of a yes or no field.
    public subscript(flag request: NeedsRequest, field: NeedsField) -> Bool {
        get { self[request, field] == "true" }
        set { self[request, field] = newValue ? "true" : "false" }
    }

    public func canSubmit(_ request: NeedsRequest) -> Bool {
        if request.kind.protected || busy.contains(request.id) { return false }
        return request.fields.allSatisfy { field in
            !field.required || !self[request, field].isEmpty
        }
    }

    public func submit(_ request: NeedsRequest) async {
        let fields: [[String: Any]] = request.fields.compactMap { field in
            guard let text = values[key(request, field)], !text.isEmpty else { return nil }
            if field.type == "file" {
                return ["name": field.name, "value": ["form": "reference", "reference": text]]
            }
            let value: Any = field.type == "boolean" ? (text == "true") : (field.type == "number" ? (Double(text) ?? 0) : text)
            return ["name": field.name, "value": ["form": "inline", "value": value]]
        }
        await respond(request, fields: fields)
    }

    public func answer(_ request: NeedsRequest, _ answer: NeedsAnswer) async {
        let fields: [[String: Any]] = [
            ["name": "answer", "value": ["form": "inline", "value": answer.rawValue]]
        ]
        await respond(request, fields: fields)
    }

    public func cancel(_ request: NeedsRequest) async {
        busy.insert(request.id)
        defer { busy.remove(request.id) }
        do {
            _ = try await EngineWire.call(engine, "needs.cancel", ["id": request.id])
            await refresh()
        } catch is CancellationError {
            return
        } catch {
            self.error = EngineWire.describe(error)
        }
    }

    private func respond(_ request: NeedsRequest, fields: [[String: Any]]) async {
        busy.insert(request.id)
        defer { busy.remove(request.id) }
        do {
            _ = try await EngineWire.call(
                engine,
                "needs.respond",
                [
                    "id": request.id,
                    "revision": request.revision,
                    "fields": fields,
                    "partial": false,
                    "idempotencyKey": "hub-\(request.id)-\(request.revision)-\(UUID().uuidString.lowercased())",
                ],
                timeout: .seconds(30)
            )
            error = nil
            await refresh()
        } catch is CancellationError {
            return
        } catch {
            self.error = EngineWire.describe(error)
        }
    }
}
