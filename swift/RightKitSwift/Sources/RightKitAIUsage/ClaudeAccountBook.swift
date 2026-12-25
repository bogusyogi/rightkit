#if os(macOS)
import Combine
import Foundation
import RightKitAgentSessions

/// The last reading of every Claude account, its shared name and its place in the list. The Swift twin of
/// `rightkit-ai-accounts`' book over the same two files.
@MainActor
public final class ClaudeAccountBook: ObservableObject {
    private struct Window: Codable, Equatable {
        var id: String?
        var label: String
        var usedFraction: Double
        var resetsAt: Date
        var seconds: Double?
    }

    private struct Entry: Codable, Equatable {
        var id: String
        var ordinal: Int
        var customName: String?
        var email: String?
        var plan: String?
        var windows: [Window]
        var capturedAt: Date

        var hasReading: Bool { !windows.isEmpty }
    }

    private struct File: Codable {
        var schema = 1
        var accounts: [Entry]
    }

    private struct LossyEntry: Decodable {
        let value: Entry?
        init(from decoder: Decoder) throws { value = try? Entry(from: decoder) }
    }

    private struct Stored: Decodable {
        var accounts: [LossyEntry]
    }

    @Published public private(set) var revision = 0
    private var entries: [Entry] = []
    private let url: URL
    private let scan: URL
    private let desktopFolder: URL
    private let profilesFolder: String
    private let wording: @Sendable () -> ClaudeUsageWording

    /// - Parameters:
    ///   - stateFolder: holds the book, the shared names and the last account scan.
    ///   - desktopFolder: Claude Desktop's data folder.
    ///   - profilesFolder: the folder of the host's own Claude Desktop profiles; a sign-in there is not listed.
    public init(stateFolder: URL, desktopFolder: URL, profilesFolder: String,
                wording: @escaping @Sendable () -> ClaudeUsageWording) {
        url = stateFolder.appendingPathComponent("claude-account-usage.json")
        scan = stateFolder.appendingPathComponent("claude-accounts-scan.json")
        self.desktopFolder = desktopFolder
        self.profilesFolder = profilesFolder
        self.wording = wording
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .secondsSince1970
        if let data = try? Data(contentsOf: url) {
            let stored = try? decoder.decode(Stored.self, from: data)
            entries = stored?.accounts.compactMap(\.value) ?? []
            // The next commit writes over the book, so one that did not read whole is kept beside it.
            if entries.count != stored?.accounts.count {
                Self.writeOwnerOnly(data, to: url.appendingPathExtension("bad"))
            }
        }
    }

    /// One stale reading per other signed-in account, on the look of `template`.
    public func otherAccountCells(template: UsageSnapshot, liveID: String, now: Date = Date()) -> [UsageSnapshot] {
        let words = wording()
        let real = signedInIDs().union([liveID])
        let names = loadNames().filter { real.contains($0.key) }
        let running = runningIDs()
        return entries.filter {
            $0.id != liveID && real.contains($0.id) && (running?.contains($0.id) ?? true)
        }.map { entry in
            let windows = entry.windows.map { window -> UsageLimitWindow in
                let id = window.id ?? (window.label == words.row("session") ? "session"
                    : window.label == words.row("weekly_all") ? "weekly_all" : window.label)
                return UsageLimitWindow(id: id, label: window.label, usedFraction: window.usedFraction,
                                        resetsAt: window.resetsAt, duration: window.seconds)
            }
            let known = entry.hasReading
            return UsageSnapshot(
                id: "\(template.id)#\(entry.id)", displayName: template.displayName, glyphName: template.glyphName,
                fidelity: template.fidelity,
                status: .stale(since: known ? entry.capturedAt : Date(timeIntervalSince1970: 0)),
                windows: UsageLimitWindow.markingExpired(windows, at: now, noReading: words.resetSinceRead),
                headlineID: "session", weeklyID: "weekly_all",
                sourceProviderID: template.providerID, plan: entry.plan,
                accountName: name(of: entry, names: names) + (known ? "" : words.neverRead),
                readAt: known ? entry.capturedAt : nil,
                accountBadge: Self.badge(name(of: entry, names: names)), accountLive: false, accountID: entry.id)
        }
    }

    private func scanned() -> [String: Any]? {
        guard let data = try? Data(contentsOf: scan),
              let json = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
        else { return nil }
        return json["found"] as? [String: Any]
    }

    private func signedInIDs() -> Set<String> {
        guard let roots = scanned()?["roots"] as? [[String: Any]]
        else { return [] }
        var ids = Set<String>()
        for root in roots {
            let path = root["dir"] as? String ?? ""
            guard !path.contains("/\(profilesFolder)/"), let id = root["signed_in"] as? String,
                  !id.isEmpty
            else { continue }
            ids.insert(id)
        }
        return ids
    }

    private func runningIDs() -> Set<String>? {
        guard let running = scanned()?["running"] as? [String]
        else { return nil }
        return Set(running)
    }

    private nonisolated static func badge(_ name: String) -> String {
        let last = name.split(separator: " ").last.map(String.init) ?? name
        return String((last.count == 1 ? last : String(name.prefix(1))).uppercased())
    }

    public func badge(forID id: String) -> String? {
        entries.first(where: { $0.id == id }).map { Self.badge(name(of: $0)) }
    }

    private func name(of entry: Entry) -> String {
        let real = signedInIDs()
        return name(of: entry, names: loadNames().filter { real.contains($0.key) })
    }

    private func name(of entry: Entry, names: [String: SharedName]) -> String {
        let shared = names[entry.id]
        if let shared, !shared.name.isEmpty { return shared.name }
        let cleared = (shared?.at ?? 0) > 0
        if !cleared, let custom = entry.customName, !custom.isEmpty { return custom }
        if let letter = Self.sharedLetter(names, id: entry.id) { return letter }
        if entry.ordinal > 0 { return Self.letterName(ordinal: entry.ordinal) }
        if let email = entry.email, !email.isEmpty { return email }
        return Self.defaultName(id: entry.id)
    }

    private nonisolated static func letterName(ordinal: Int) -> String {
        guard (1...26).contains(ordinal), let scalar = UnicodeScalar(64 + ordinal) else { return "Claude \(ordinal)" }
        return "Claude \(Character(scalar))"
    }

    private struct SharedName: Codable, Equatable {
        var name: String = ""
        var at: Int64 = 0
        var seen: Int64 = 0

        init(name: String = "", at: Int64 = 0, seen: Int64 = 0) {
            self.name = name
            self.at = at
            self.seen = seen
        }

        init(from decoder: Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            name = try box.decodeIfPresent(String.self, forKey: .name) ?? ""
            at = try box.decodeIfPresent(Int64.self, forKey: .at) ?? 0
            seen = try box.decodeIfPresent(Int64.self, forKey: .seen) ?? 0
        }
    }

    private struct LossyName: Decodable {
        let value: SharedName?
        init(from decoder: Decoder) throws { value = try? SharedName(from: decoder) }
    }

    private struct NamesFile: Decodable {
        var accounts: [String: LossyName]
    }

    private struct NamesOut: Encodable {
        var schema = 1
        var accounts: [String: SharedName]
    }

    private nonisolated static let maxNameAccounts = 200
    private nonisolated static let maxNameChars = 40
    private static let futureSlackMs: Int64 = 5 * 60 * 1000

    private var namesURL: URL {
        url.deletingLastPathComponent().appendingPathComponent("claude-account-names.json")
    }

    private var namesCache: (stamp: Date, size: Int, names: [String: SharedName])?

    private nonisolated static func cleanName(_ text: String) -> String {
        String(text.trimmingCharacters(in: .whitespacesAndNewlines)
            .unicodeScalars.filter { !CharacterSet.controlCharacters.contains($0) }
            .map(Character.init).prefix(maxNameChars))
    }

    private func loadNames() -> [String: SharedName] { loadNamesChecked() ?? [:] }

    private func loadNamesChecked() -> [String: SharedName]? {
        let attributes: [FileAttributeKey: Any]
        do { attributes = try FileManager.default.attributesOfItem(atPath: namesURL.path) } catch {
            return (error as NSError).code == NSFileReadNoSuchFileError ? [:] : nil
        }
        let stamp = (attributes[.modificationDate] as? Date) ?? .distantPast
        let size = (attributes[.size] as? Int) ?? 0
        if let cache = namesCache, cache.stamp == stamp, cache.size == size { return cache.names }
        guard size <= 256 * 1024, let data = try? Data(contentsOf: namesURL),
              let file = try? JSONDecoder().decode(NamesFile.self, from: data) else { return nil }
        let limit = Int64(Date().timeIntervalSince1970 * 1000) + Self.futureSlackMs
        var names: [String: SharedName] = [:]
        for (id, lossy) in file.accounts.sorted(by: { $0.key < $1.key }) {
            guard RightKitClaudeDesktopSessionFiles.isAccountID(id), names.count < Self.maxNameAccounts, var entry = lossy.value,
                  entry.at >= 0, entry.seen >= 0, entry.at <= limit, entry.seen <= limit else { continue }
            entry.name = Self.cleanName(entry.name)
            names[id] = entry
        }
        namesCache = (stamp, size, names)
        return names
    }

    private func saveNames(_ names: [String: SharedName]) {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        guard let data = try? encoder.encode(NamesOut(accounts: names)) else { return }
        try? FileManager.default.createDirectory(at: namesURL.deletingLastPathComponent(),
                                                 withIntermediateDirectories: true)
        Self.writeOwnerOnly(data, to: namesURL)
        namesCache = nil
    }

    private func noteSeen(_ items: [(id: String, seen: Date)]) {
        guard var names = loadNamesChecked() else { return }
        var changed = false
        for item in items where names[item.id] == nil && names.count < Self.maxNameAccounts {
            let date = item.seen.timeIntervalSince1970 > 0 ? item.seen : Date()
            names[item.id] = SharedName(seen: Int64(date.timeIntervalSince1970 * 1000))
            changed = true
        }
        if changed { saveNames(names) }
    }

    private func setSharedName(id: String, name: String) {
        guard var names = loadNamesChecked(),
              names[id] != nil || names.count < Self.maxNameAccounts else { return }
        let now = Int64(Date().timeIntervalSince1970 * 1000)
        var entry = names[id] ?? SharedName(seen: now)
        entry.name = Self.cleanName(name)
        entry.at = now
        names[id] = entry
        saveNames(names)
    }

    private nonisolated static func sharedLetter(_ names: [String: SharedName], id: String) -> String? {
        guard let mine = names[id] else { return nil }
        func key(_ entry: SharedName, _ id: String) -> (Int64, String) { (entry.seen == 0 ? .max : entry.seen, id) }
        let mineKey = key(mine, id)
        let rank = names.filter { key($0.value, $0.key) < mineKey }.count
        return letterName(ordinal: rank + 1)
    }

    private func adopt(folders: [String: Date], activeID: String?) {
        var ids = folders.keys.filter { id in !entries.contains { $0.id == id } }
            .sorted { (folders[$0] ?? .distantPast, $0) < (folders[$1] ?? .distantPast, $1) }
        if let activeID, !entries.contains(where: { $0.id == activeID }), !ids.contains(activeID) {
            ids.append(activeID)
        }
        guard !ids.isEmpty else { return }
        for id in ids {
            entries.append(Entry(id: id, ordinal: nextOrdinal, customName: nil, email: nil, plan: nil,
                                 windows: [], capturedAt: Date(timeIntervalSince1970: 0)))
        }
        commit()
    }

    public nonisolated static func defaultName(id: String) -> String { "Claude \(id.prefix(8))" }

    private var nextOrdinal: Int { (entries.map(\.ordinal).max() ?? 0) + 1 }

    public func activeName(id: String, email: String?) -> String? {
        if let entry = entries.first(where: { $0.id == id }) { return name(of: entry, names: loadNames()) }
        guard let email, !email.isEmpty else { return nil }
        return email
    }

    /// Keeps the windows that state both a use and a reset; an unchanged reading is written once a minute.
    public func record(id: String, email: String?, plan: String?, windows: [UsageLimitWindow],
                at now: Date = Date()) {
        let kept = windows.compactMap { window -> Window? in
            guard let used = window.usedFraction, let resetsAt = window.resetsAt else { return nil }
            return Window(id: window.id, label: window.label, usedFraction: used, resetsAt: resetsAt,
                          seconds: window.duration)
        }
        guard !kept.isEmpty else { return }
        let address = (email?.isEmpty ?? true) ? nil : email
        if let index = entries.firstIndex(where: { $0.id == id }) {
            let old = entries[index]
            if old.windows == kept, old.plan == plan, old.email == (address ?? old.email),
               now.timeIntervalSince(old.capturedAt) < 60 { return }
            entries[index].windows = kept
            entries[index].plan = plan
            entries[index].email = address ?? old.email
            entries[index].capturedAt = now
        } else {
            entries.append(Entry(id: id, ordinal: nextOrdinal, customName: nil, email: address,
                                 plan: plan, windows: kept, capturedAt: now))
        }
        commit()
    }

    public func rename(id: String, to proposed: String) {
        let folders = accountFolders()
        let trimmed = String(proposed.trimmingCharacters(in: .whitespacesAndNewlines).prefix(60))
        let value = trimmed.isEmpty ? nil : trimmed
        guard let index = entries.firstIndex(where: { $0.id == id }) else {
            guard let value, folders[id] != nil else { return }
            entries.append(Entry(id: id, ordinal: nextOrdinal, customName: value, email: nil, plan: nil,
                                 windows: [], capturedAt: Date(timeIntervalSince1970: 0)))
            setSharedName(id: id, name: value)
            commit()
            return
        }
        let shared = loadNames()[id]?.name
        guard entries[index].customName != value || (shared ?? "") != (value ?? "") else { return }
        setSharedName(id: id, name: value ?? "")
        entries[index].customName = value
        if value == nil, !entries[index].hasReading, folders[id] != nil { entries.remove(at: index) }
        commit()
    }

    public func forget(id: String, keepingActive activeID: String?) {
        guard id != activeID, accountFolders()[id] == nil, entries.contains(where: { $0.id == id }) else { return }
        entries.removeAll { $0.id == id }
        commit()
    }

    private func accountFolders() -> [String: Date] {
        RightKitClaudeDesktopSessionFiles.accountFolders(in: desktopFolder)
    }

    private func commit() {
        revision &+= 1
        let encoder = JSONEncoder()
        encoder.dateEncodingStrategy = .secondsSince1970
        encoder.outputFormatting = [.sortedKeys]
        guard let data = try? encoder.encode(File(accounts: entries)) else { return }
        try? FileManager.default.createDirectory(at: url.deletingLastPathComponent(),
                                                 withIntermediateDirectories: true)
        Self.writeOwnerOnly(data, to: url)
    }

    /// Both files hold sign-in addresses or names, and `rightkit-ai-accounts` keeps them to the owner.
    private nonisolated static func writeOwnerOnly(_ data: Data, to url: URL) {
        do { try data.write(to: url, options: .atomic) } catch { return }
        try? FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: url.path)
    }

    /// The accounts as the settings window reads them: the active one first, then the latest readings.
    public func published(activeID: String?, codeID: String?, codeEmail: String?) -> [[String: Any]] {
        let folders = accountFolders()
        func row(_ entry: Entry, active: Bool, names: [String: SharedName]) -> [String: Any] {
            var row: [String: Any] = [
                "id": entry.id,
                "name": name(of: entry, names: names),
                "active": active,
                "onDisk": folders[entry.id] != nil,
                "capturedAt": entry.hasReading ? entry.capturedAt.timeIntervalSince1970 : NSNull(),
                "windows": entry.windows.map { window -> [String: Any] in
                    var item: [String: Any] = [
                        "label": window.label,
                        "usedFraction": window.usedFraction,
                        "resetsAt": window.resetsAt.timeIntervalSince1970,
                    ]
                    if let seconds = window.seconds { item["seconds"] = seconds }
                    return item
                },
            ]
            if let email = entry.email { row["email"] = email }
            if let plan = entry.plan { row["plan"] = plan }
            return row
        }
        let address = (codeEmail?.isEmpty ?? true) ? nil : codeEmail
        adopt(folders: folders, activeID: activeID)
        noteSeen(entries.map { ($0.id, folders[$0.id] ?? ($0.hasReading ? $0.capturedAt : Date())) })
        let names = loadNames()
        var all = entries
        all = all.map { entry in
            var entry = entry
            if entry.email == nil, entry.id == codeID, !entry.hasReading { entry.email = address }
            return entry
        }
        func rank(_ entry: Entry) -> (Bool, Date, Date, String) {
            (entry.id == activeID, entry.hasReading ? entry.capturedAt : .distantPast,
             folders[entry.id] ?? .distantPast, entry.id)
        }
        all.sort { a, b in
            let x = rank(a), y = rank(b)
            if x.0 != y.0 { return x.0 }
            if x.1 != y.1 { return x.1 > y.1 }
            if x.2 != y.2 { return x.2 > y.2 }
            return x.3 < y.3
        }
        return all.map { row($0, active: $0.id == activeID, names: names) }
    }
}
#endif
