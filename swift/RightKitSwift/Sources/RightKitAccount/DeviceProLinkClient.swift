import Foundation
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif
import RightKitHTTP
import RightKitLicense

/// The two device-lease calls an entitled device makes outside ``LicenseActivationClient``: a code
/// for a Windows desktop, and the release of its own lease. Failures are ``AccountSessionError``.
public struct DeviceProLinkClient: Sendable {
    public var windowsLinkURL: URL
    public var leaseRemoveURL: URL
    public var transport: any ContinuityBridgeTransport
    /// The refusal text for a status the server answered without a message.
    public var windowsCodeRefused: @Sendable (Int) -> String

    public init(
        windowsLinkURL: URL, leaseRemoveURL: URL, transport: any ContinuityBridgeTransport,
        windowsCodeRefused: @escaping @Sendable (Int) -> String
    ) {
        self.windowsLinkURL = windowsLinkURL
        self.leaseRemoveURL = leaseRemoveURL
        self.transport = transport
        self.windowsCodeRefused = windowsCodeRefused
    }

    /// The device routes of `app` on its licence site: `v1/pro/<app>/devices/...`.
    public init(
        site: URL, app: String, transport: any ContinuityBridgeTransport,
        windowsCodeRefused: @escaping @Sendable (Int) -> String
    ) {
        let devices = site.appendingPathComponent("v1/pro/\(app)/devices")
        self.init(
            windowsLinkURL: devices.appendingPathComponent("windows-link/request"),
            leaseRemoveURL: devices.appendingPathComponent("lease/remove"),
            transport: transport,
            windowsCodeRefused: windowsCodeRefused
        )
    }

    public func requestWindowsLinkCode(activationToken: String, leaseId: String, deviceId: String) async throws -> WindowsLinkCode {
        let payload = [
            "activationToken": activationToken,
            "leaseId": leaseId,
            "deviceIdHash": LicenseActivationClient.deviceIDHash(deviceId),
        ]
        let (data, response) = try await transport.send(Self.post(windowsLinkURL, payload: payload))
        guard let http = response as? HTTPURLResponse else { throw AccountSessionError.badResponse }
        guard (200..<300).contains(http.statusCode) else {
            let message = HTTPClient.message(from: data)
            throw AccountSessionError.serverRejected(message.isEmpty ? windowsCodeRefused(http.statusCode) : message)
        }
        guard let code = try? JSONDecoder().decode(WindowsLinkCode.self, from: data), !code.code.isEmpty else {
            throw AccountSessionError.badResponse
        }
        return code
    }

    public func leaseRemovalRequest(leaseId: String, deviceId: String) -> URLRequest {
        Self.post(leaseRemoveURL, payload: ["deviceIdHash": LicenseActivationClient.deviceIDHash(deviceId), "leaseId": leaseId])
    }

    private static func post(_ url: URL, payload: [String: String]) -> URLRequest {
        var request = URLRequest(url: url)
        request.httpMethod = "POST"
        request.timeoutInterval = 18
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.httpBody = try? JSONSerialization.data(withJSONObject: payload)
        return request
    }
}
