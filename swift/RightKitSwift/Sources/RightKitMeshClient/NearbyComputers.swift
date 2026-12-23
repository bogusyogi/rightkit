import Foundation
import Network

/// Finds the computers on the local network by their Bonjour records and hands each new set of addresses to the host.
public enum NearbyComputers {
    private static let service = "_irohv1._udp"
    private static let addressesKey = "user-data"

    /// - Parameters:
    ///   - log: receives the browser's outcomes (waiting, failed).
    ///   - apply: called with the endpoint ids and their addresses each time the set of computers changes.
    public static func follow(
        log: @escaping MeshEventSink,
        _ apply: @MainActor @Sendable ([String: String]) async -> Void
    ) async {
        while !Task.isCancelled {
            let (found, sink) = AsyncStream.makeStream(of: [String: String].self, bufferingPolicy: .bufferingNewest(1))
            let browser = NWBrowser(for: .bonjourWithTXTRecord(type: service, domain: nil), using: NWParameters())
            browser.browseResultsChangedHandler = { results, _ in
                sink.yield(addresses(in: results))
            }
            browser.stateUpdateHandler = { state in
                switch state {
                case .waiting(let error):
                    log("nearby.browse", "outcome=waiting \(MeshLogText.describe(error))", true)
                case .failed(let error):
                    log("nearby.browse", "outcome=error \(MeshLogText.describe(error))", true)
                    sink.finish()
                default: break
                }
            }
            browser.start(queue: .global(qos: .utility))
            for await computers in found where !computers.isEmpty { await apply(computers) }
            browser.cancel()
            try? await Task.sleep(for: .seconds(5))
        }
    }

    private static func addresses(in results: Set<NWBrowser.Result>) -> [String: String] {
        var found: [String: String] = [:]
        for result in results {
            guard case .service(let name, _, _, _) = result.endpoint,
                  let endpoint = endpointID(serviceName: name),
                  case .bonjour(let record) = result.metadata,
                  let addresses = record.dictionary[addressesKey] else { continue }
            found[endpoint] = addresses
        }
        return found
    }

    private static func endpointID(serviceName: String) -> String? {
        let alphabet = Array("abcdefghijklmnopqrstuvwxyz234567".utf8)
        var bytes: [UInt8] = []
        var pending = 0
        var bits = 0
        for character in serviceName.lowercased().utf8 {
            guard let digit = alphabet.firstIndex(of: character) else { return nil }
            pending = (pending << 5) | digit
            bits += 5
            if bits >= 8 {
                bits -= 8
                bytes.append(UInt8(pending >> bits))
                pending &= (1 << bits) - 1
            }
        }
        guard bytes.count == 32 else { return nil }
        return bytes.map { String(format: "%02x", $0) }.joined()
    }
}
