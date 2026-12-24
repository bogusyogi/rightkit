import Foundation

/// Words for where a Claude session runs. The host localizes them.
public struct RightKitClaudeSurfaceLabels: Sendable {
    public var desktop: String
    public var vsCode: String
    public var agent: String
    public var terminal: String

    public init(desktop: String, vsCode: String, agent: String, terminal: String) {
        self.desktop = desktop
        self.vsCode = vsCode
        self.agent = agent
        self.terminal = terminal
    }

    public func surface(_ entrypoint: String?) -> String {
        switch entrypoint {
        case "claude-desktop", "claude-desktop-3p": return desktop
        case "claude-vscode":                       return vsCode
        case "local-agent":                         return agent
        default:                                    return terminal
        }
    }
}

/// One `sessions/<pid>.json` file Claude Code writes.
public struct RightKitClaudeSessionRecord {
    public let pid: Int32
    public let startedAt: Date?
    public let sessionID: String?
    public let cwd: String
    public let reportsStatus: Bool
    public let entrypoint: String?
    public let hostSessionID: String?
    public let session: RightKitAgentSession

    public var isDesktopHosted: Bool {
        entrypoint == "claude-desktop" || entrypoint == "claude-desktop-3p"
    }

    public init?(json: [String: Any], labels: RightKitClaudeSurfaceLabels) {
        guard let pid = (json["pid"] as? NSNumber)?.int32Value,
              let cwd = json["cwd"] as? String else { return nil }

        let raw = json["status"] as? String
        let tempo = json["tempo"] as? String
        let state: RightKitAgentSession.State
        let reportsStatus: Bool
        switch (tempo, raw) {
        case ("blocked", _), (_, "waiting"): (state, reportsStatus) = (.waiting, true)
        case ("active", _), (_, "busy"):     (state, reportsStatus) = (.busy, true)
        case ("idle", _), (_, "idle"):       (state, reportsStatus) = (.idle, true)
        default:                             (state, reportsStatus) = (.idle, false)
        }

        let millis = (json["statusUpdatedAt"] as? NSNumber)?.doubleValue
            ?? (json["updatedAt"] as? NSNumber)?.doubleValue

        let entrypoint = json["entrypoint"] as? String

        self.pid = pid
        self.sessionID = json["sessionId"] as? String
        self.cwd = cwd
        self.reportsStatus = reportsStatus
        self.entrypoint = entrypoint
        self.hostSessionID = json["hostSessionId"] as? String
        if let started = (json["startedAt"] as? NSNumber)?.doubleValue {
            self.startedAt = Date(timeIntervalSince1970: started / 1000)
        } else {
            self.startedAt = (json["procStart"] as? String).flatMap(Self.parseProcStart)
        }

        let folder = (cwd as NSString).lastPathComponent
        self.session = RightKitAgentSession(
            id: "claude.\(pid)",
            name: (json["name"] as? String) ?? folder,
            detail: "\(labels.surface(entrypoint)) · \(folder)",
            state: state,
            waitingFor: (json["waitingFor"] as? String) ?? (json["needs"] as? String),
            since: millis.map { Date(timeIntervalSince1970: $0 / 1000) }
                ?? self.startedAt ?? Date(),
            processID: pid
        )
    }

    public func session(state: RightKitAgentSession.State, since: Date) -> RightKitAgentSession {
        RightKitAgentSession(id: session.id, name: session.name, detail: session.detail,
                             state: state, waitingFor: nil, since: since,
                             processID: session.processID)
    }

    public static func parseProcStart(_ text: String) -> Date? {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.timeZone = TimeZone(identifier: "UTC")
        formatter.dateFormat = "EEE MMM d HH:mm:ss yyyy"
        let collapsed = text.split(separator: " ", omittingEmptySubsequences: true).joined(separator: " ")
        return formatter.date(from: collapsed)
    }
}

/// Which of several Claude profiles shows a session that more than one of them can see.
public struct RightKitClaudeSessionOwnership {
    public let own: URL
    public let directories: [URL]
    public let accounts: [String: String]
    public let transcripts: [String: RightKitClaudeTranscriptReader]
    public let index: RightKitClaudeDesktopSessionIndex
    public var isShown: (URL) -> Bool = { _ in true }

    public init(own: URL,
                directories: [URL],
                accounts: [String: String],
                transcripts: [String: RightKitClaudeTranscriptReader],
                index: RightKitClaudeDesktopSessionIndex) {
        self.own = own
        self.directories = directories
        self.accounts = accounts
        self.transcripts = transcripts
        self.index = index
    }

    /// The ownership of each of several profiles, in order. `isShown` answers for a profile's id.
    public static func each(
        of profiles: [(id: String, sessions: URL, projects: URL, account: String?)],
        index: RightKitClaudeDesktopSessionIndex, isShown: @escaping (String) -> Bool
    ) -> [RightKitClaudeSessionOwnership] {
        var ids: [String: String] = [:]
        var accounts: [String: String] = [:]
        var transcripts: [String: RightKitClaudeTranscriptReader] = [:]
        for profile in profiles {
            ids[profile.sessions.path] = profile.id
            if let account = profile.account { accounts[profile.sessions.path] = account }
            transcripts[profile.sessions.path] = RightKitClaudeTranscriptReader(projects: profile.projects)
        }
        return profiles.map { [ids] profile in
            var ownership = RightKitClaudeSessionOwnership(
                own: profile.sessions, directories: profiles.map(\.sessions), accounts: accounts,
                transcripts: transcripts, index: index)
            ownership.isShown = { directory in ids[directory.path].map(isShown) ?? true }
            return ownership
        }
    }

    public func claims(_ record: RightKitClaudeSessionRecord, foundIn directory: URL) -> Bool {
        let owner = owner(of: record, foundIn: directory)
        guard !isShown(owner), let account = accounts[owner.path],
              let stand = directories.first(where: {
                  $0.path != owner.path && accounts[$0.path] == account && isShown($0)
              })
        else { return owner.path == own.path }
        return stand.path == own.path
    }

    private func owner(of record: RightKitClaudeSessionRecord, foundIn directory: URL) -> URL {
        guard record.isDesktopHosted,
              let host = record.hostSessionID,
              let account = index.account(forHostSession: host),
              let target = directories.first(where: { accounts[$0.path] == account })
        else { return directory }
        return target
    }

    @MainActor
    public func snapshot() -> RightKitClaudeSessionOwnership {
        var shown: [String: Bool] = [:]
        for directory in directories { shown[directory.path] = isShown(directory) }
        var copy = self
        copy.isShown = { shown[$0.path] ?? true }
        return copy
    }

    public func reader(for directory: URL) -> RightKitClaudeTranscriptReader? {
        transcripts[directory.path]
    }
}
