#if !os(watchOS)
import Foundation

public struct DaemonConfig: Codable, Equatable, Sendable, Identifiable {
    public enum TargetKind: String, Codable, Equatable, Sendable {
        case computer
        case cloud
    }
    public var id: String { base }

    public var base: String
    public var token: String
    public var label: String
    public var targetKind: TargetKind

    public var linkPeerID: String? {
        targetKind == .computer ? DeviceLink.peerID(fromBase: base) : nil
    }

    public var usesTLS: Bool {
        if linkPeerID != nil { return true }
        return URL(string: base)?.scheme?.lowercased() == "https"
    }

    public var origin: String {
        if linkPeerID != nil { return label }
        return URL(string: base)?.host.map { host in
            if let port = URL(string: base)?.port { return "\(host):\(port)" }
            return host
        } ?? base
    }

    public init(
        base: String,
        token: String,
        label: String = "",
        targetKind: TargetKind = .computer
    ) {
        self.base = DaemonConfig.normalizeBase(base)
        self.token = token.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedLabel = label.trimmingCharacters(in: .whitespacesAndNewlines)
        self.label = trimmedLabel.isEmpty ? DaemonConfig.hostLabel(from: base) : trimmedLabel
        self.targetKind = targetKind
    }

    private enum CodingKeys: String, CodingKey {
        case base
        case label
        case targetKind
        case token
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        let base = try container.decode(String.self, forKey: .base)
        let label = try container.decodeIfPresent(String.self, forKey: .label) ?? ""
        let token = try container.decodeIfPresent(String.self, forKey: .token) ?? ""
        let targetKind = try container.decodeIfPresent(TargetKind.self, forKey: .targetKind) ?? .computer
        self.init(base: base, token: token, label: label, targetKind: targetKind)
    }

    public func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(base, forKey: .base)
        try container.encode(label, forKey: .label)
        try container.encode(targetKind, forKey: .targetKind)
    }

    public static func normalizeBase(_ raw: String) -> String {
        var s = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        while s.hasSuffix("/") { s.removeLast() }
        return s
    }

    public static func isValidBase(_ raw: String) -> Bool {
        if DeviceLink.peerID(fromBase: normalizeBase(raw)) != nil { return true }
        guard let url = URL(string: normalizeBase(raw)),
              ["http", "https"].contains(url.scheme?.lowercased()),
              url.host?.isEmpty == false else { return false }
        return true
    }

    public static func linkComputer(peerID: String, label: String) -> DaemonConfig {
        DaemonConfig(base: DeviceLink.peerBase(peerID), token: "", label: label, targetKind: .computer)
    }

    public static func hostLabel(from raw: String) -> String {
        guard let url = URL(string: normalizeBase(raw)), let host = url.host else { return "daemon" }
        if let port = url.port { return "\(host):\(port)" }
        return host
    }

    public static func fromCloudPairingURL(_ url: URL) -> DaemonConfig? {
        guard let components = URLComponents(url: url, resolvingAgainstBaseURL: false) else { return nil }
        let items = components.queryItems ?? []
        func value(_ name: String) -> String? {
            items.first(where: { $0.name == name })?.value?.trimmingCharacters(in: .whitespacesAndNewlines)
        }
        guard value("target") == "cloud",
              let base = value("base"), let token = value("token"),
              isValidBase(base), DeviceLink.peerID(fromBase: base) == nil,
              !token.isEmpty else {
            return nil
        }
        return DaemonConfig(
            base: base,
            token: token,
            label: value("label") ?? "",
            targetKind: .cloud
        )
    }
}
#endif
