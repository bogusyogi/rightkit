import Foundation
import RightKitEngineClient

/// Decodes engine replies with snake_case keys.
public enum MonJSON {
    public static func decode<T: Decodable>(_ type: T.Type, from data: Data) throws -> T {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return try decoder.decode(type, from: data)
    }
}

/// Typed engine calls for the monitor and overview. Errors pass through unchanged; the host words them.
public enum MonEngine {
    public static func call<P: Encodable & Sendable, R: Decodable & Sendable>(
        _ engine: any EngineClient,
        _ method: String,
        _ params: P,
        as type: R.Type,
        timeout: Duration
    ) async throws -> R {
        let body = try JSONEncoder().encode(params)
        let data = try await engine.call(method, params: body, timeout: timeout)
        return try MonJSON.decode(type, from: data)
    }

    public static func call<R: Decodable & Sendable>(
        _ engine: any EngineClient,
        _ method: String,
        as type: R.Type,
        timeout: Duration
    ) async throws -> R {
        try await call(engine, method, EngineEmpty(), as: type, timeout: timeout)
    }
}

public enum MonPlatform {
    public static var isWindows: Bool {
        #if os(Windows)
        return true
        #else
        return false
        #endif
    }
}

public struct MonIdentity: Decodable, Sendable {
    public let pid: Int
    public let startTime: Int

    public init(pid: Int, startTime: Int) {
        self.pid = pid
        self.startTime = startTime
    }
}

public struct MonMember: Decodable, Sendable {
    public let identity: MonIdentity
    public let name: String
    public let cpuUsagePercent: Double
    public let memoryBytes: Double
    public let threads: Double?
    public let startedAt: Double?
}

public struct MonDiskIo: Decodable, Sendable {
    public let readBytes: Double
    public let writtenBytes: Double
    public let totalReadBytes: Double
    public let totalWrittenBytes: Double
}

public struct MonProcess: Decodable, Sendable, Identifiable {
    public let key: String
    public let name: String
    public let bundleId: String?
    public let appPath: String?
    public let lead: MonIdentity
    public let cpuUsagePercent: Double
    public let memoryBytes: Double
    public let residentBytes: Double?
    public let diskIo: MonDiskIo?
    public let threads: Double?
    public let startedAt: Double?
    public let executable: String?
    public let members: [MonMember]
    public let canAct: Bool
    public let refusal: String?

    public var id: String { key }

    public var historyKey: String { "\(lead.pid):\(lead.startTime)" }
}

public struct MonPort: Decodable, Sendable {
    public let proto: String
    public let family: String
    public let address: String
    public let port: Int

    private enum CodingKeys: String, CodingKey {
        case proto = "protocol"
        case family, address, port
    }
}

public struct MonConnection: Decodable, Sendable {
    public let proto: String
    public let family: String
    public let remoteAddress: String
    public let remotePort: Int

    private enum CodingKeys: String, CodingKey {
        case proto = "protocol"
        case family, remoteAddress, remotePort
    }
}

public struct MonInspection: Decodable, Sendable {
    public let listening: [MonPort]?
    public let connections: [MonConnection]?
    public let openFiles: [String]?
    public let notes: [String]?
}

struct MonProcessParams: Encodable, Sendable {
    let key: String
    let pid: Int
    let startTime: Int
}

struct MonInspectParams: Encodable, Sendable {
    let pid: Int
    let startTime: Int
}

struct MonRevealParams: Encodable, Sendable {
    let path: String
}

struct MonSinceParams: Encodable, Sendable {
    var sinceMs: Int64?
}

public struct MonInspectState: Sendable {
    public let row: MonProcess
    public var result: MonInspection?
    public var error: String?
    public var loading: Bool

    public init(row: MonProcess, result: MonInspection?, error: String?, loading: Bool) {
        self.row = row
        self.result = result
        self.error = error
        self.loading = loading
    }
}

public struct MonProcSample: Sendable {
    public let cpu: Double
    public let memory: Double
    public let disk: Double?
    public let total: Double?
    public let members: String
    public let at: Date

    public init(cpu: Double, memory: Double, disk: Double?, total: Double?, members: String, at: Date) {
        self.cpu = cpu
        self.memory = memory
        self.disk = disk
        self.total = total
        self.members = members
        self.at = at
    }
}

public struct MonMetric<Value: Decodable & Sendable>: Decodable, Sendable {
    public let value: Value?
}

public struct MonStatus: Decodable, Sendable {
    public let cpuUsagePercent: MonMetric<Double>?
    public let memoryUsedBytes: MonMetric<Double>?
    public let memoryTotalBytes: MonMetric<Double>?
    public let memoryPressure: MonMetric<String>?
    public let swapUsedBytes: MonMetric<Double>?
    public let swapTotalBytes: MonMetric<Double>?

    public var cpu: Double? { cpuUsagePercent?.value }
    public var memUsed: Double? { memoryUsedBytes?.value }
    public var memTotal: Double? { memoryTotalBytes?.value }
    public var pressure: String? { memoryPressure?.value }
    public var swapUsed: Double? { swapUsedBytes?.value }
    public var swapTotal: Double? { swapTotalBytes?.value }
}

public struct MonSample: Decodable, Sendable {
    public let ts: Double
    public let cpu: Double
    public let memUsed: Double
    public let memTotal: Double
    public let swapUsed: Double
    public let swapTotal: Double
    public let pressure: String?
    public let netDown: Double?
    public let netUp: Double?

    public init(
        ts: Double, cpu: Double, memUsed: Double, memTotal: Double, swapUsed: Double, swapTotal: Double,
        pressure: String?, netDown: Double?, netUp: Double?
    ) {
        self.ts = ts
        self.cpu = cpu
        self.memUsed = memUsed
        self.memTotal = memTotal
        self.swapUsed = swapUsed
        self.swapTotal = swapTotal
        self.pressure = pressure
        self.netDown = netDown
        self.netUp = netUp
    }

    public var time: Date { Date(timeIntervalSince1970: ts / 1000) }
    public var memPercent: Double { memTotal > 0 ? memUsed / memTotal * 100 : 0 }
}

public struct MonSystemReadings: Decodable, Sendable {
    public struct Network: Decodable, Sendable {
        public let interface: String?
        public let kind: String?
        public let down: Double
        public let up: Double
    }

    public struct Battery: Decodable, Sendable {
        public let percent: Double
        public let charging: Bool?
        public let cycles: Double?
        public let health: Double?
        public let celsius: Double?
        public let watts: Double?
        public let minutes: Double?
        public let toFull: Bool?
    }

    public struct Fan: Decodable, Sendable {
        public let name: String
        public let rpm: Double?
        public let percent: Double?
    }

    public struct Temperature: Decodable, Sendable {
        public let name: String
        public let celsius: Double
    }

    public let network: Network?
    public let battery: Battery?
    public let fans: [Fan]?
    public let temperatures: [Temperature]?
}

public struct MonLimit: Decodable, Sendable {
    public let label: String
    public let usedFraction: Double
    public let seconds: Double?

    public init(label: String, usedFraction: Double, seconds: Double?) {
        self.label = label
        self.usedFraction = usedFraction
        self.seconds = seconds
    }
}

public struct MonAccount: Decodable, Sendable, Identifiable {
    public let id: String
    public let name: String
    public let connected: Bool?
    public let limits: [MonLimit]?

    public init(id: String, name: String, connected: Bool?, limits: [MonLimit]?) {
        self.id = id
        self.name = name
        self.connected = connected
        self.limits = limits
    }
}

public struct MonPermission: Decodable, Sendable, Identifiable {
    public let id: String
    public let title: String?
    public let status: String
    public let required: Bool?

    public init(id: String, title: String?, status: String, required: Bool?) {
        self.id = id
        self.title = title
        self.status = status
        self.required = required
    }
}

public struct MonNotchState: Decodable, Sendable {
    public let accounts: [MonAccount]
    public let permissions: [MonPermission]
    public let system: MonSystemReadings?

    private enum CodingKeys: String, CodingKey {
        case accounts, permissions, system
    }

    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        accounts = (try? container.decodeIfPresent([MonAccount].self, forKey: .accounts)) ?? []
        permissions = (try? container.decodeIfPresent([MonPermission].self, forKey: .permissions)) ?? []
        system = try? container.decodeIfPresent(MonSystemReadings.self, forKey: .system)
    }

    public static func parse(_ data: Data?) -> MonNotchState? {
        guard let data else { return nil }
        return try? JSONDecoder().decode(MonNotchState.self, from: data)
    }
}
