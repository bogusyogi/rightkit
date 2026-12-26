#if !os(watchOS)
import Foundation

public struct RoutineRun: Codable, Identifiable, Equatable, Sendable {
    public let scheduleId: String
    public let epochMinute: Int64
    public let status: String
    public let sessionId: String
    public let message: String
    public let exitCode: Int?
    public let deliveryStatus: String?

    public var id: String { "\(scheduleId)-\(epochMinute)" }
}

public struct Routine: Codable, Identifiable, Equatable, Sendable {
    public let id: String
    public let cronExpr: String
    public let prompt: String
    public let timeZone: String
    public let paused: Bool
    public let mode: String
    public let nextDueEpochMinute: Int64?
    public let latestRun: RoutineRun?
    public let runs: [RoutineRun]

    private enum CodingKeys: String, CodingKey {
        case id, cronExpr, prompt, timeZone, paused, mode, nextDueEpochMinute, latestRun, runs
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        id = try container.decode(String.self, forKey: .id)
        cronExpr = try container.decode(String.self, forKey: .cronExpr)
        prompt = try container.decode(String.self, forKey: .prompt)
        timeZone = try container.decode(String.self, forKey: .timeZone)
        paused = try container.decode(Bool.self, forKey: .paused)
        mode = try container.decode(String.self, forKey: .mode)
        nextDueEpochMinute = try container.decodeIfPresent(Int64.self, forKey: .nextDueEpochMinute)
        latestRun = try container.decodeIfPresent(RoutineRun.self, forKey: .latestRun)
        runs = try container.decodeIfPresent([RoutineRun].self, forKey: .runs) ?? []
    }

    fileprivate init(copying other: Routine, runs: [RoutineRun]) {
        id = other.id
        cronExpr = other.cronExpr
        prompt = other.prompt
        timeZone = other.timeZone
        paused = other.paused
        mode = other.mode
        nextDueEpochMinute = other.nextDueEpochMinute
        latestRun = other.latestRun
        self.runs = runs
    }
}

public struct DaemonRoutinesClient: Sendable {
    private let config: DaemonConfig
    private let session: URLSession

    public init(config: DaemonConfig, session: URLSession = .shared) {
        self.config = config
        self.session = session
    }

    private struct ListResponse: Decodable { let schedules: [Routine] }
    private struct MutationResponse: Decodable { let schedule: Routine }
    private struct RunNowResponse: Decodable { let latestRun: RoutineRun? }
    private struct RunsResponse: Decodable { let runs: [RoutineRun] }
    private struct CreateBody: Encodable { let cronExpr: String; let prompt: String; let timeZone: String }
    private struct EmptyBody: Encodable, Sendable {}
    private struct ScheduleParams: Encodable, Sendable { let scheduleId: String }
    private struct LinkCreateParams: Encodable, Sendable {
        let cronExpr: String
        let prompt: String
        let timeZone: String
    }

    private var rpc: LinkRPC? {
        config.linkPeerID.map { LinkRPC(peerID: $0, transport: DeviceLink.transport) }
    }

    public func list() async throws -> [Routine] {
        if let rpc {
            let response: ListResponse = try await rpc.call(.scheduleList, LinkEmptyParams())
            return response.schedules
        }
        return try await decoded(ListResponse.self, path: "/schedules", method: "GET").schedules
    }

    public func create(cronExpr: String, prompt: String, timeZone: String) async throws -> Routine {
        if let rpc {
            let response: MutationResponse = try await rpc.call(
                .scheduleCreate, LinkCreateParams(cronExpr: cronExpr, prompt: prompt, timeZone: timeZone)
            )
            return Routine(copying: response.schedule, runs: [])
        }
        let body = try encode(CreateBody(cronExpr: cronExpr, prompt: prompt, timeZone: timeZone))
        let response = try await decoded(MutationResponse.self, path: "/schedules", method: "POST", body: body)
        return Routine(copying: response.schedule, runs: [])
    }

    public func setPaused(id: String, paused: Bool) async throws {
        if let rpc {
            let _: LinkEmptyResult = try await rpc.call(paused ? .schedulePause : .scheduleResume, ScheduleParams(scheduleId: id))
            return
        }
        _ = try await perform(
            path: "/schedules/\(encodedId(id))/\(paused ? "pause" : "resume")",
            method: "POST",
            body: try encode(EmptyBody())
        )
    }

    public func runNow(id: String) async throws -> RoutineRun? {
        if let rpc {
            let response: RunNowResponse = try await rpc.call(.scheduleRun, ScheduleParams(scheduleId: id))
            return response.latestRun
        }
        let response = try await decoded(
            RunNowResponse.self, path: "/schedules/\(encodedId(id))/run", method: "POST", body: try encode(EmptyBody()))
        return response.latestRun
    }

    public func delete(id: String) async throws {
        if let rpc {
            let _: LinkEmptyResult = try await rpc.call(.scheduleDelete, ScheduleParams(scheduleId: id))
            return
        }
        _ = try await perform(path: "/schedules/\(encodedId(id))", method: "DELETE")
    }

    public func runs(id: String) async throws -> [RoutineRun] {
        if let rpc {
            let response: RunsResponse = try await rpc.call(.scheduleRuns, ScheduleParams(scheduleId: id))
            return response.runs
        }
        return try await decoded(RunsResponse.self, path: "/schedules/\(encodedId(id))/runs", method: "GET").runs
    }

    private func encodedId(_ id: String) -> String {
        var allowed = CharacterSet.urlPathAllowed
        allowed.remove(charactersIn: "/")
        return id.addingPercentEncoding(withAllowedCharacters: allowed) ?? id
    }

    private func encode<T: Encodable>(_ value: T) throws -> Data {
        do {
            return try JSONEncoder().encode(value)
        } catch {
            throw DaemonError.transport(error.localizedDescription)
        }
    }

    private func makeRequest(path: String, method: String, body: Data?) throws -> URLRequest {
        guard let url = URL(string: config.base + path) else {
            throw DaemonError.transport("invalid URL for path \(path)")
        }
        var request = URLRequest(url: url)
        request.httpMethod = method
        request.setValue("Bearer \(config.token)", forHTTPHeaderField: "Authorization")
        if let body {
            request.httpBody = body
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        }
        return request
    }

    private func perform(path: String, method: String, body: Data? = nil) async throws -> Data {
        let request = try makeRequest(path: path, method: method, body: body)
        let data: Data
        let response: URLResponse
        do {
            (data, response) = try await session.data(for: request)
        } catch let error as DaemonError {
            throw error
        } catch {
            throw DaemonError.transport(error.localizedDescription)
        }
        guard let http = response as? HTTPURLResponse else {
            throw DaemonError.transport("non-HTTP response")
        }
        guard (200..<300).contains(http.statusCode) else {
            throw DaemonError.http(status: http.statusCode, body: String(data: data, encoding: .utf8) ?? "")
        }
        return data
    }

    private func decoded<T: Decodable>(_ type: T.Type, path: String, method: String, body: Data? = nil) async throws -> T {
        let data = try await perform(path: path, method: method, body: body)
        do {
            return try JSONDecoder().decode(T.self, from: data)
        } catch {
            throw DaemonError.decoding(error.localizedDescription)
        }
    }
}
#endif
